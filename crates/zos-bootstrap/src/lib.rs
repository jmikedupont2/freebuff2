//! ZOS FFI plugin and recursive zoospore bootstrap target.
//!
//! `zos-bootstrap` is both:
//! - a standard `zos_plugin_*` C-ABI cdylib (`libzos_bootstrap.so`), and
//! - the `zos-bootstrap` spore executable.
//!
//! The `bootstrap` operation copies the spore executable into
//! `<target>/bin/zos-bootstrap`, writes a re-runnable `<target>/bootstrap.sh`,
//! and launches the new zoospore there. Each spore self-bootstraps by copying
//! itself into nested child targets (`<target>/zoospore-<depth>-<index>/`) and
//! launching those copies until `max_depth` is reached.

use std::collections::HashSet;
use std::env;
use std::ffi::{CStr, CString};
use std::fs::{self, OpenOptions};
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

const NAME: &str = "zos-bootstrap";
const VERSION: &str = "0.1.0";
const DESCRIPTION: &str = "zos-bootstrap - recursive zoospore bootstrap target: launch a zoospore at a target and self-bootstrap recursively";
const OPERATIONS: &[&str] = &["status", "about", "tile", "config", "bootstrap", "inspect"];

const DEFAULT_MAX_DEPTH: u32 = 2;
const MAX_DEPTH_LIMIT: u32 = 8;
const DEFAULT_BRANCHING: u32 = 1;
const MAX_BRANCHING: u32 = 8;
const MAX_TOTAL_SPORES: u64 = 256;

const STATE_FILE: &str = "spore.json";
const BOOTSTRAP_SCRIPT: &str = "bootstrap.sh";
const SPORE_BIN_REL: &str = "bin/zos-bootstrap";

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[derive(Clone, Debug)]
pub struct PluginConfig {
    root: PathBuf,
    binary: Option<PathBuf>,
    max_depth: u32,
    branching: u32,
    recursive: bool,
    wait: bool,
    name: Option<String>,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            root: env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            binary: None,
            max_depth: DEFAULT_MAX_DEPTH,
            branching: DEFAULT_BRANCHING,
            recursive: true,
            wait: true,
            name: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SporeArgs {
    pub root: PathBuf,
    pub spore_id: String,
    pub depth: u32,
    pub max_depth: u32,
    pub branching: u32,
    pub recursive: bool,
    pub parent: Option<PathBuf>,
}

#[derive(Clone, Debug)]
struct BootstrapOptions {
    target: PathBuf,
    binary: PathBuf,
    spore_id: String,
    max_depth: u32,
    branching: u32,
    recursive: bool,
    wait: bool,
}

fn nonempty_str<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn u32_value(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
}

fn nonempty_u32(map: &Map<String, Value>, key: &str) -> Option<u32> {
    map.get(key).and_then(u32_value)
}

fn resolve_path(base: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn sanitize_spore_id(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        format!("zoospore-{}", std::process::id())
    } else {
        out
    }
}

fn apply_map(cfg: &mut PluginConfig, map: &Map<String, Value>) {
    if let Some(root) = nonempty_str(map, "root") {
        cfg.root = resolve_path(&cfg.root, root);
    }
    if let Some(binary) = nonempty_str(map, "binary").or_else(|| nonempty_str(map, "spore_binary")) {
        cfg.binary = Some(PathBuf::from(binary));
    }
    if let Some(v) = nonempty_u32(map, "max_depth") {
        cfg.max_depth = v;
    }
    if let Some(v) = nonempty_u32(map, "branching") {
        cfg.branching = v;
    }
    if let Some(v) = map.get("recursive").and_then(Value::as_bool) {
        cfg.recursive = v;
    }
    if let Some(v) = map.get("wait").and_then(Value::as_bool) {
        cfg.wait = v;
    }
    if let Some(name) = nonempty_str(map, "name").or_else(|| nonempty_str(map, "spore_id")) {
        cfg.name = Some(name.to_string());
    }
}

fn build_config(raw: &str) -> Result<PluginConfig, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(PluginConfig::default());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("config is not JSON: {e}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "config is not an object".to_string())?;
    let mut cfg = PluginConfig::default();
    apply_map(&mut cfg, object);
    Ok(cfg)
}

fn config_with_input(config: &PluginConfig, map: &Map<String, Value>) -> PluginConfig {
    let mut cfg = config.clone();
    apply_map(&mut cfg, map);
    cfg
}

fn configured_binary(cfg: &PluginConfig) -> Option<PathBuf> {
    cfg.binary
        .as_ref()
        .map(|p| resolve_path(&cfg.root, &p.to_string_lossy()))
}

fn config_value(cfg: &PluginConfig) -> Value {
    json!({
        "root": path_string(&cfg.root),
        "binary": configured_binary(cfg).map(|p| path_string(&p)),
        "max_depth": cfg.max_depth,
        "max_depth_limit": MAX_DEPTH_LIMIT,
        "branching": cfg.branching,
        "branching_limit": MAX_BRANCHING,
        "total_spore_limit": MAX_TOTAL_SPORES,
        "recursive": cfg.recursive,
        "wait": cfg.wait,
        "name": cfg.name,
    })
}

fn input_object(input: &str) -> Result<Map<String, Value>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|e| format!("input is not JSON: {e}"))?;
    match value {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(Map::new()),
        other => Err(format!("input must be a JSON object, got {other}")),
    }
}

fn combined_output(out: &std::process::Output) -> String {
    let mut text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stderr.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    if text.is_empty() {
        format!("exit status {}", out.status)
    } else {
        text
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn validate_limits(max_depth: u32, branching: u32) -> Result<u64, String> {
    if max_depth > MAX_DEPTH_LIMIT {
        return Err(format!(
            "max_depth {max_depth} exceeds cap {MAX_DEPTH_LIMIT}"
        ));
    }
    if branching > MAX_BRANCHING {
        return Err(format!(
            "branching {branching} exceeds cap {MAX_BRANCHING}"
        ));
    }
    let mut total: u64 = 1;
    let mut level: u64 = 1;
    for _ in 0..max_depth {
        level = level.saturating_mul(branching as u64);
        total = total.saturating_add(level);
        if total > MAX_TOTAL_SPORES {
            return Err(format!(
                "spore tree would have at least {total} zoospores (cap {MAX_TOTAL_SPORES}); reduce max_depth or branching"
            ));
        }
    }
    Ok(total)
}

fn target_from_input(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<PathBuf, String> {
    let raw = nonempty_str(map, "target")
        .or_else(|| nonempty_str(map, "target_dir"))
        .ok_or_else(|| {
            "target is required (a directory path, absolute or relative to root)".to_string()
        })?;
    let target = resolve_path(&cfg.root, raw);
    if target == PathBuf::from("/") {
        return Err("refusing to bootstrap at filesystem root /".to_string());
    }
    Ok(target)
}

fn sanitize_target(target: &Path) -> Result<PathBuf, String> {
    if target == Path::new("/") {
        return Err("refusing to bootstrap at filesystem root /".to_string());
    }
    Ok(target.to_path_buf())
}

fn set_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let meta = fs::metadata(path)
            .map_err(|e| format!("could not stat {}: {e}", path.display()))?;
        let mut perms = meta.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)
            .map_err(|e| format!("could not chmod {}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn copy_executable(src: &Path, dst: &Path) -> Result<(), String> {
    let src = fs::canonicalize(src)
        .map_err(|e| format!("could not resolve executable {}: {e}", src.display()))?;
    if !src.is_file() {
        return Err(format!("executable is not a file: {}", src.display()));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    let same = fs::canonicalize(dst).ok().as_deref() == Some(src.as_path());
    if !same {
        if let Some(parent) = dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::copy(&src, dst).map_err(|e| {
            format!(
                "could not copy executable {} to {}: {e}",
                src.display(),
                dst.display()
            )
        })?;
    }
    set_executable(dst)?;
    Ok(())
}

fn write_state(target: &Path, state: &Value) -> Result<(), String> {
    let pretty = serde_json::to_string_pretty(state)
        .map_err(|e| format!("could not encode spore state: {e}"))?;
    let path = target.join(STATE_FILE);
    fs::write(&path, pretty + "\n")
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(())
}

fn read_state(target: &Path) -> Option<Value> {
    let text = fs::read_to_string(target.join(STATE_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_bootstrap_script(
    target: &Path,
    spore_id: &str,
    depth: u32,
    max_depth: u32,
    branching: u32,
    recursive: bool,
) -> Result<(), String> {
    let no_rec = if recursive { "" } else { " --no-recursive" };
    let script = format!(
        "#!/bin/sh\nset -eu\nhere=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\nexec \"$here/{SPORE_BIN_REL}\" spore --root \"$here\" --spore-id {spore_id} --depth {depth} --max-depth {max_depth} --branching {branching}{no_rec}\n"
    );
    let path = target.join(BOOTSTRAP_SCRIPT);
    fs::write(&path, script)
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    set_executable(&path)?;
    Ok(())
}

fn child_spore_id(spore_id: &str, index: u32) -> String {
    format!("{spore_id}-{index}")
}

fn child_spore_dir(root: &Path, child_depth: u32, index: u32) -> PathBuf {
    root.join(format!("zoospore-{child_depth}-{index}"))
}

pub fn run_spore(args: SporeArgs) -> Result<Value, String> {
    let root = sanitize_target(&args.root)?;
    validate_limits(args.max_depth, args.branching)?;
    if args.depth > args.max_depth {
        return Err(format!(
            "spore depth {} exceeds max_depth {}",
            args.depth, args.max_depth
        ));
    }
    let spore_id = sanitize_spore_id(&args.spore_id);
    fs::create_dir_all(root.join("bin"))
        .map_err(|e| format!("could not create {}: {e}", root.join("bin").display()))?;

    let current_exe = env::current_exe()
        .map_err(|e| format!("could not determine current executable: {e}"))?;
    let spore_bin = root.join(SPORE_BIN_REL);
    copy_executable(&current_exe, &spore_bin)?;
    write_bootstrap_script(
        &root,
        &spore_id,
        args.depth,
        args.max_depth,
        args.branching,
        args.recursive,
    )?;

    let parent = args.parent.as_ref().map(|p| path_string(p));
    let mut state = json!({
        "plugin": NAME,
        "version": VERSION,
        "spore_id": spore_id.clone(),
        "pid": std::process::id(),
        "depth": args.depth,
        "max_depth": args.max_depth,
        "branching": args.branching,
        "recursive": args.recursive,
        "parent": parent,
        "target": path_string(&root),
        "binary": path_string(&spore_bin),
        "bootstrap_script": path_string(&root.join(BOOTSTRAP_SCRIPT)),
        "status": "running",
        "started_unix": now_unix(),
        "children": [],
    });
    write_state(&root, &state)?;

    let mut children: Vec<Value> = Vec::new();
    let mut failure: Option<String> = None;

    if args.recursive && args.depth < args.max_depth && args.branching > 0 {
        let child_depth = args.depth + 1;
        for index in 0..args.branching {
            let child_id = child_spore_id(&spore_id, index);
            let child_root = child_spore_dir(&root, child_depth, index);
            let attempt = (|| -> Result<Value, String> {
                fs::create_dir_all(&child_root).map_err(|e| {
                    format!("could not create child target {}: {e}", child_root.display())
                })?;
                let child_bin = child_root.join(SPORE_BIN_REL);
                let self_exe = env::current_exe()
                    .map_err(|e| format!("could not determine current executable: {e}"))?;
                copy_executable(&self_exe, &child_bin)?;

                let mut command = Command::new(&child_bin);
                command
                    .arg("spore")
                    .arg("--root")
                    .arg(&child_root)
                    .arg("--spore-id")
                    .arg(&child_id)
                    .arg("--depth")
                    .arg(child_depth.to_string())
                    .arg("--max-depth")
                    .arg(args.max_depth.to_string())
                    .arg("--branching")
                    .arg(args.branching.to_string())
                    .arg("--parent")
                    .arg(&root);
                if !args.recursive {
                    command.arg("--no-recursive");
                }
                let out = command.output().map_err(|e| {
                    format!(
                        "could not launch zoospore {child_id} at {}: {e}",
                        child_root.display()
                    )
                })?;
                let child_state = read_state(&child_root);
                let child_status = child_state
                    .as_ref()
                    .and_then(|s| s.get("status"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                let entry = json!({
                    "spore_id": child_id,
                    "target": path_string(&child_root),
                    "state_file": path_string(&child_root.join(STATE_FILE)),
                    "pid": child_state.as_ref().and_then(|s| s.get("pid")).cloned().unwrap_or(Value::Null),
                    "depth": child_depth,
                    "status": child_status,
                    "exit_code": out.status.code(),
                });
                if !out.status.success() {
                    return Err(format!(
                        "zoospore {child_id} at {} exited {:?}: {}",
                        child_root.display(),
                        out.status.code(),
                        combined_output(&out)
                    ));
                }
                Ok(entry)
            })();
            match attempt {
                Ok(entry) => children.push(entry),
                Err(error) => {
                    children.push(json!({
                        "spore_id": child_id,
                        "target": path_string(&child_root),
                        "state_file": path_string(&child_root.join(STATE_FILE)),
                        "depth": child_depth,
                        "status": "failed",
                        "exit_code": Value::Null,
                        "error": error,
                    }));
                    failure = Some(error);
                    break;
                }
            }
        }
    }

    let status = if failure.is_some() { "failed" } else { "bootstrapped" };
    state["children"] = json!(children);
    state["status"] = json!(status);
    state["completed_unix"] = json!(now_unix());
    if let Some(error) = &failure {
        state["error"] = json!(error);
    }
    write_state(&root, &state)?;
    match failure {
        Some(error) => Err(error),
        None => Ok(state),
    }
}

fn launch_zoospore(opts: &BootstrapOptions) -> Result<Value, String> {
    let target = sanitize_target(&opts.target)?;
    validate_limits(opts.max_depth, opts.branching)?;
    let binary = fs::canonicalize(&opts.binary).map_err(|e| {
        format!(
            "spore binary is not usable at {}: {e}",
            opts.binary.display()
        )
    })?;
    if !binary.is_file() {
        return Err(format!("spore binary is not a file: {}", binary.display()));
    }
    let spore_id = sanitize_spore_id(&opts.spore_id);
    fs::create_dir_all(target.join("bin"))
        .map_err(|e| format!("could not create {}: {e}", target.join("bin").display()))?;
    let spore_bin = target.join(SPORE_BIN_REL);
    copy_executable(&binary, &spore_bin)?;
    write_bootstrap_script(
        &target,
        &spore_id,
        0,
        opts.max_depth,
        opts.branching,
        opts.recursive,
    )?;

    let state_path = target.join(STATE_FILE);
    if state_path.exists() {
        fs::remove_file(&state_path)
            .map_err(|e| format!("could not clear old {}: {e}", state_path.display()))?;
    }

    let mut command = Command::new(&spore_bin);
    command
        .arg("spore")
        .arg("--root")
        .arg(&target)
        .arg("--spore-id")
        .arg(&spore_id)
        .arg("--depth")
        .arg("0")
        .arg("--max-depth")
        .arg(opts.max_depth.to_string())
        .arg("--branching")
        .arg(opts.branching.to_string());
    if !opts.recursive {
        command.arg("--no-recursive");
    }

    let mut base = json!({
        "ok": true,
        "action": "bootstrap",
        "target": path_string(&target),
        "spore_id": spore_id,
        "spore_bin": path_string(&spore_bin),
        "max_depth": opts.max_depth,
        "branching": opts.branching,
        "recursive": opts.recursive,
        "state_file": path_string(&state_path),
        "bootstrap_script": path_string(&target.join(BOOTSTRAP_SCRIPT)),
    });

    if opts.wait {
        let out = command.output().map_err(|e| {
            format!(
                "could not launch zoospore at {}: {e}",
                target.display()
            )
        })?;
        if !out.status.success() {
            return Err(format!(
                "zoospore at {} exited {:?}: {}",
                target.display(),
                out.status.code(),
                combined_output(&out)
            ));
        }
        let state = read_state(&target).ok_or_else(|| {
            format!(
                "zoospore exited successfully but did not write {}",
                state_path.display()
            )
        })?;
        base["waited"] = json!(true);
        base["pid"] = state.get("pid").cloned().unwrap_or(Value::Null);
        base["state"] = state;
        Ok(base)
    } else {
        let log_path = target.join("spore.log");
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("could not open {}: {e}", log_path.display()))?;
        let log_err = log
            .try_clone()
            .map_err(|e| format!("could not duplicate {}: {e}", log_path.display()))?;
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err))
            .spawn()
            .map_err(|e| format!("could not launch zoospore at {}: {e}", target.display()))?;
        base["waited"] = json!(false);
        base["pid"] = json!(child.id());
        base["log"] = json!(path_string(&log_path));
        base["note"] = json!("zoospore detached; poll spore.json or call inspect");
        Ok(base)
    }
}

fn resolve_binary(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<PathBuf, String> {
    let map_bin =
        nonempty_str(map, "binary").or_else(|| nonempty_str(map, "spore_binary"));
    let env_bin = env::var("ZOS_BOOTSTRAP_BIN").ok();
    let env_bin = env_bin.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let explicit = if let Some(binary) = map_bin {
        Some(resolve_path(&cfg.root, binary))
    } else if let Some(binary) = &cfg.binary {
        Some(resolve_path(&cfg.root, &binary.to_string_lossy()))
    } else {
        env_bin.map(|binary| resolve_path(&cfg.root, binary))
    };
    if let Some(path) = explicit {
        if path.is_file() {
            return fs::canonicalize(&path)
                .map_err(|e| format!("could not resolve {}: {e}", path.display()));
        }
        return Err(format!("configured spore binary not found: {}", path.display()));
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = env::current_exe() {
        let name = exe.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let looks_like_spore = (name == "zos-bootstrap"
            || name.starts_with("zos-bootstrap-")
            || name.starts_with("zos_bootstrap-"))
            && !name.ends_with(".so");
        if looks_like_spore {
            candidates.push(exe);
        }
    }
    candidates.push(cfg.root.join("crates/zos-bootstrap/target/release/zos-bootstrap"));
    candidates.push(cfg.root.join("crates/zos-bootstrap/target/debug/zos-bootstrap"));
    candidates.push(cfg.root.join("target/release/zos-bootstrap"));
    candidates.push(cfg.root.join("target/debug/zos-bootstrap"));
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            candidates.push(dir.join("zos-bootstrap"));
        }
    }

    let mut tried = Vec::new();
    for candidate in candidates {
        tried.push(path_string(&candidate));
        if candidate.is_file() {
            if let Ok(canonical) = fs::canonicalize(&candidate) {
                return Ok(canonical);
            }
        }
    }
    let shown = if tried.len() > 12 {
        format!("{} ...", tried[..12].join(", "))
    } else {
        tried.join(", ")
    };
    Err(format!(
        "could not find zos-bootstrap spore binary; build crates/zos-bootstrap (cargo build --release --manifest-path crates/zos-bootstrap/Cargo.toml) or set config binary / ZOS_BOOTSTRAP_BIN; tried: {shown}"
    ))
}

fn inspect_target(target: &Path) -> Result<Value, String> {
    let target = sanitize_target(target)?;
    if !target.join(STATE_FILE).is_file() {
        return Err(format!(
            "no {} at {} (target is not a zoospore root)",
            STATE_FILE,
            target.display()
        ));
    }
    let mut spores: Vec<Value> = Vec::new();
    let mut stack = vec![target.clone()];
    let mut seen = HashSet::new();
    while let Some(dir) = stack.pop() {
        let canonical = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen.insert(canonical) {
            continue;
        }
        let Some(state) = read_state(&dir) else {
            continue;
        };
        if let Some(children) = state.get("children").and_then(Value::as_array) {
            for child in children {
                if let Some(child_target) = child.get("target").and_then(Value::as_str) {
                    stack.push(PathBuf::from(child_target));
                }
            }
        }
        spores.push(json!({
            "spore_id": state.get("spore_id").cloned().unwrap_or(Value::Null),
            "pid": state.get("pid").cloned().unwrap_or(Value::Null),
            "depth": state.get("depth").cloned().unwrap_or(Value::Null),
            "max_depth": state.get("max_depth").cloned().unwrap_or(Value::Null),
            "status": state.get("status").cloned().unwrap_or(Value::Null),
            "target": path_string(&dir),
            "state_file": path_string(&dir.join(STATE_FILE)),
            "children": state.get("children").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
        }));
    }
    spores.sort_by_key(|s| {
        (
            s.get("depth").and_then(Value::as_u64).unwrap_or(0),
            s.get("spore_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        )
    });
    let max_depth_seen = spores
        .iter()
        .filter_map(|s| s.get("depth").and_then(Value::as_u64))
        .max()
        .unwrap_or(0);
    Ok(json!({
        "ok": true,
        "target": path_string(&target),
        "spore_count": spores.len(),
        "max_depth_seen": max_depth_seen,
        "spores": spores,
    }))
}

fn run(config: &PluginConfig, operation: &str, input: &str) -> Result<Value, String> {
    let op = operation.trim().to_ascii_lowercase();
    let map = input_object(input)?;
    let call_config = config_with_input(config, &map);
    match op.as_str() {
        "about" | "status" => Ok(json!({
            "ok": true,
            "plugin": NAME,
            "version": VERSION,
            "description": DESCRIPTION,
            "engine": "rust (cdylib C ABI + spore executable)",
            "operations": OPERATIONS,
            "config": config_value(&call_config),
            "integration": {
                "manifest": "deploy/zos-bootstrap.manifest.json",
                "docs": "docs/ZOS_BOOTSTRAP.md",
                "spore_cli": "zos-bootstrap spore --root <target> --depth 0 --max-depth 2 --branching 1",
                "native_cli": "zos invoke zos-bootstrap bootstrap '{\"target\":\"/path/to/target\",\"max_depth\":2,\"branching\":1}'",
            },
        })),
        "tile" => Ok(json!({
            "ok": true,
            "tile": "bootstrap",
            "title": "Recursive zoospore bootstrap target",
            "engine": "rust/zos-ffi",
            "actions": ["bootstrap", "inspect"],
            "artifact": "crates/zos-bootstrap/target/release/zos-bootstrap",
            "plugin": "crates/zos-bootstrap/target/release/libzos_bootstrap.so",
        })),
        "config" => Ok(json!({
            "ok": true,
            "config": config_value(&call_config),
        })),
        "bootstrap" => {
            let target = target_from_input(&call_config, &map)?;
            let binary = resolve_binary(&call_config, &map)?;
            validate_limits(call_config.max_depth, call_config.branching)?;
            let spore_id = call_config
                .name
                .clone()
                .unwrap_or_else(|| format!("zoospore-{}", std::process::id()));
            let opts = BootstrapOptions {
                target,
                binary,
                spore_id: sanitize_spore_id(&spore_id),
                max_depth: call_config.max_depth,
                branching: call_config.branching,
                recursive: call_config.recursive,
                wait: call_config.wait,
            };
            launch_zoospore(&opts)
        }
        "inspect" => {
            let target = target_from_input(&call_config, &map)?;
            inspect_target(&target)
        }
        other => Err(format!(
            "unknown operation '{other}' (expected one of: {})",
            OPERATIONS.join(", ")
        )),
    }
}

// ------------------------------------------------------------------- CLI

const USAGE: &str = "zos-bootstrap — recursive zoospore bootstrap target

Usage:
  zos-bootstrap spore --root <dir> [--spore-id <id>] [--depth <n>] [--max-depth <n>] [--branching <n>] [--parent <dir>] [--no-recursive]
  zos-bootstrap bootstrap --target <dir> [--max-depth <n>] [--branching <n>] [--name <id>] [--no-recursive] [--no-wait]
  zos-bootstrap inspect --target <dir>
  zos-bootstrap self-check
  zos-bootstrap --version

Limits: max_depth <= 8, branching <= 8, total zoospores <= 256.";

fn take_arg(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn parse_u32_arg(value: String, flag: &str) -> Result<u32, String> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("{flag} expects a non-negative integer, got '{value}'"))
}

fn parse_spore_args(args: &[String]) -> Result<SporeArgs, String> {
    let mut root: Option<PathBuf> = None;
    let mut spore_id: Option<String> = None;
    let mut depth = 0u32;
    let mut max_depth = DEFAULT_MAX_DEPTH;
    let mut branching = DEFAULT_BRANCHING;
    let mut recursive = true;
    let mut parent: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => root = Some(PathBuf::from(take_arg(args, &mut i, "--root")?)),
            "--spore-id" => spore_id = Some(take_arg(args, &mut i, "--spore-id")?),
            "--depth" => depth = parse_u32_arg(take_arg(args, &mut i, "--depth")?, "--depth")?,
            "--max-depth" => {
                max_depth = parse_u32_arg(take_arg(args, &mut i, "--max-depth")?, "--max-depth")?
            }
            "--branching" => {
                branching = parse_u32_arg(take_arg(args, &mut i, "--branching")?, "--branching")?
            }
            "--parent" => parent = Some(PathBuf::from(take_arg(args, &mut i, "--parent")?)),
            "--recursive" => recursive = true,
            "--no-recursive" => recursive = false,
            other => return Err(format!("unknown spore argument '{other}'")),
        }
        i += 1;
    }
    let root = root.ok_or_else(|| "spore: --root <dir> is required".to_string())?;
    let spore_id = spore_id.unwrap_or_else(|| format!("zoospore-{}", std::process::id()));
    Ok(SporeArgs {
        root,
        spore_id,
        depth,
        max_depth,
        branching,
        recursive,
        parent,
    })
}

fn parse_bootstrap_cli(args: &[String]) -> Result<BootstrapOptions, String> {
    let root = env::current_dir().map_err(|e| format!("could not determine cwd: {e}"))?;
    let mut target: Option<PathBuf> = None;
    let mut max_depth = DEFAULT_MAX_DEPTH;
    let mut branching = DEFAULT_BRANCHING;
    let mut recursive = true;
    let mut wait = true;
    let mut name: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" => target = Some(PathBuf::from(take_arg(args, &mut i, "--target")?)),
            "--max-depth" => {
                max_depth = parse_u32_arg(take_arg(args, &mut i, "--max-depth")?, "--max-depth")?
            }
            "--branching" => {
                branching = parse_u32_arg(take_arg(args, &mut i, "--branching")?, "--branching")?
            }
            "--name" | "--spore-id" => name = Some(take_arg(args, &mut i, "--name")?),
            "--no-recursive" => recursive = false,
            "--recursive" => recursive = true,
            "--no-wait" | "--detached" => wait = false,
            "--wait" => wait = true,
            other => return Err(format!("unknown bootstrap argument '{other}'")),
        }
        i += 1;
    }
    let target = target.ok_or_else(|| "bootstrap: --target <dir> is required".to_string())?;
    let target = resolve_path(&root, &target.to_string_lossy());
    validate_limits(max_depth, branching)?;
    let binary = env::current_exe()
        .map_err(|e| format!("could not determine current executable: {e}"))?;
    let spore_id = sanitize_spore_id(
        &name.unwrap_or_else(|| format!("zoospore-{}", std::process::id())),
    );
    Ok(BootstrapOptions {
        target,
        binary,
        spore_id,
        max_depth,
        branching,
        recursive,
        wait,
    })
}

fn parse_target_cli(args: &[String]) -> Result<PathBuf, String> {
    let root = env::current_dir().map_err(|e| format!("could not determine cwd: {e}"))?;
    let mut target: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" => target = Some(PathBuf::from(take_arg(args, &mut i, "--target")?)),
            other => return Err(format!("unknown inspect argument '{other}'")),
        }
        i += 1;
    }
    let target = target.ok_or_else(|| "inspect: --target <dir> is required".to_string())?;
    Ok(resolve_path(&root, &target.to_string_lossy()))
}

fn print_json(value: &Value) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{text}"),
        Err(_) => println!("{value}"),
    }
}

pub fn cli_main(args: Vec<String>) -> i32 {
    if args.is_empty() {
        eprintln!("{USAGE}");
        return 2;
    }
    match args[0].as_str() {
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            0
        }
        "version" | "--version" | "-V" => {
            println!("{NAME} {VERSION}");
            0
        }
        "self-check" => {
            let binary = env::current_exe()
                .map(|p| path_string(&p))
                .unwrap_or_default();
            print_json(&json!({
                "ok": true,
                "plugin": NAME,
                "version": VERSION,
                "binary": binary,
                "operations": OPERATIONS,
            }));
            0
        }
        "spore" => match parse_spore_args(&args[1..]) {
            Ok(spore_args) => match run_spore(spore_args) {
                Ok(state) => {
                    print_json(&state);
                    0
                }
                Err(error) => {
                    eprintln!("{NAME}: spore: {error}");
                    1
                }
            },
            Err(error) => {
                eprintln!("{NAME}: {error}");
                2
            }
        },
        "bootstrap" => match parse_bootstrap_cli(&args[1..]) {
            Ok(options) => match launch_zoospore(&options) {
                Ok(value) => {
                    print_json(&value);
                    0
                }
                Err(error) => {
                    eprintln!("{NAME}: bootstrap: {error}");
                    1
                }
            },
            Err(error) => {
                eprintln!("{NAME}: {error}");
                2
            }
        },
        "inspect" => match parse_target_cli(&args[1..]) {
            Ok(target) => match inspect_target(&target) {
                Ok(value) => {
                    print_json(&value);
                    0
                }
                Err(error) => {
                    eprintln!("{NAME}: inspect: {error}");
                    1
                }
            },
            Err(error) => {
                eprintln!("{NAME}: {error}");
                2
            }
        },
        other => {
            eprintln!("{NAME}: unknown command '{other}'\n{USAGE}");
            2
        }
    }
}

// ------------------------------------------------------------------- FFI

const NAME_C: &[u8] = b"zos-bootstrap\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-bootstrap - recursive zoospore bootstrap target: launch a zoospore at a target and self-bootstrap recursively\0";

#[no_mangle]
pub extern "C" fn zos_plugin_name() -> *const c_char {
    NAME_C.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn zos_plugin_version() -> *const c_char {
    VERSION_C.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn zos_plugin_description() -> *const c_char {
    DESCRIPTION_C.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn zos_plugin_init(config_json: *const c_char) -> *mut c_void {
    let result = std::panic::catch_unwind(|| {
        let raw = read_string(config_json);
        build_config(&raw)
    });
    match result {
        Ok(Ok(config)) => Box::into_raw(Box::new(config)) as *mut c_void,
        Ok(Err(e)) => {
            eprintln!("{NAME}: init refused: {e}");
            std::ptr::null_mut()
        }
        Err(_) => {
            eprintln!("{NAME}: init panicked");
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "C" fn zos_plugin_destroy(handle: *mut c_void) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle as *mut PluginConfig) });
    }
}

#[no_mangle]
pub extern "C" fn zos_plugin_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(unsafe { CString::from_raw(ptr) });
    }
}

#[no_mangle]
pub extern "C" fn zos_plugin_invoke(
    handle: *mut c_void,
    operation: *const c_char,
    input: *const c_char,
) -> *mut c_char {
    let answer = std::panic::catch_unwind(|| {
        if handle.is_null() {
            return json!({"ok": false, "error": "no handle: zos_plugin_init refused config"});
        }
        let config = unsafe { &*(handle as *const PluginConfig) };
        let operation = read_string(operation);
        let input = read_string(input);
        match run(config, &operation, &input) {
            Ok(value) => value,
            Err(e) => json!({"ok": false, "error": e}),
        }
    })
    .unwrap_or_else(|_| json!({"ok": false, "error": "the plugin panicked; no answer"}));

    match CString::new(answer.to_string()) {
        Ok(text) => text.into_raw(),
        Err(_) => CString::new(r#"{"ok":false,"error":"answer contains a NUL"}"#)
            .expect("literal")
            .into_raw(),
    }
}

fn read_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = env::temp_dir().join(format!(
            "zos-bootstrap-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

    #[test]
    fn about_and_config_report_limits() {
        let cfg = build_config(
            r#"{"root":"/tmp/zos-bootstrap-root","binary":"bin/custom-spore","max_depth":3,"branching":2,"recursive":false,"wait":false,"name":"seed"}"#,
        )
        .unwrap();
        assert_eq!(cfg.max_depth, 3);
        assert_eq!(cfg.branching, 2);
        assert!(!cfg.recursive);
        assert!(!cfg.wait);
        let about = run(&cfg, "about", "{}").unwrap();
        assert_eq!(about["plugin"], NAME);
        let ops = about["operations"].as_array().unwrap();
        for expected in ["bootstrap", "inspect", "config"] {
            assert!(ops.iter().any(|v| v == expected), "missing {expected}");
        }
        let config = run(&cfg, "config", "{}").unwrap();
        assert_eq!(config["config"]["max_depth"], 3);
        assert_eq!(config["config"]["branching"], 2);
        assert_eq!(config["config"]["recursive"], false);
        assert_eq!(config["config"]["wait"], false);
        assert_eq!(config["config"]["name"], "seed");
        assert_eq!(
            config["config"]["binary"],
            "/tmp/zos-bootstrap-root/bin/custom-spore"
        );
    }

    #[test]
    fn validates_depth_branching_and_total_cap() {
        assert_eq!(validate_limits(0, 5).unwrap(), 1);
        assert_eq!(validate_limits(2, 0).unwrap(), 1);
        assert_eq!(validate_limits(2, 1).unwrap(), 3);
        assert_eq!(validate_limits(2, 2).unwrap(), 7);
        assert_eq!(validate_limits(3, 2).unwrap(), 15);
        assert!(validate_limits(MAX_DEPTH_LIMIT + 1, 1).is_err());
        assert!(validate_limits(2, MAX_BRANCHING + 1).is_err());
        assert!(validate_limits(3, 8).is_err());
    }

    #[test]
    fn target_requires_path_and_rejects_root() {
        let cfg = build_config(r#"{"root":"/tmp/zos-bootstrap-root"}"#).unwrap();
        let empty = json!({});
        let error = target_from_input(&cfg, empty.as_object().unwrap()).unwrap_err();
        assert!(error.contains("target is required"));
        let root = json!({"target": "/"});
        let error = target_from_input(&cfg, root.as_object().unwrap()).unwrap_err();
        assert!(error.contains("filesystem root"));
        let relative = json!({"target": "spores"});
        assert_eq!(
            target_from_input(&cfg, relative.as_object().unwrap()).unwrap(),
            PathBuf::from("/tmp/zos-bootstrap-root/spores")
        );
    }

    #[test]
    fn spore_ids_and_child_paths_are_bounded_names() {
        assert_eq!(sanitize_spore_id(" spore 0/a "), "spore-0-a");
        assert_eq!(sanitize_spore_id("///"), format!("zoospore-{}", std::process::id()));
        assert_eq!(child_spore_id("seed", 0), "seed-0");
        assert_eq!(
            child_spore_dir(Path::new("/tmp/target"), 1, 0),
            PathBuf::from("/tmp/target/zoospore-1-0")
        );
    }

    #[test]
    fn inspect_rejects_non_spore_directory() {
        let dir = temp_dir("inspect-missing");
        let error = inspect_target(&dir).unwrap_err();
        assert!(error.contains("spore.json"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn depth_zero_spore_bootstraps_itself_and_writes_script() {
        let root = temp_dir("depth-zero");
        let state = run_spore(SporeArgs {
            root: root.clone(),
            spore_id: "seed".to_string(),
            depth: 0,
            max_depth: 0,
            branching: 2,
            recursive: true,
            parent: None,
        })
        .unwrap();
        assert_eq!(state["status"], "bootstrapped");
        assert_eq!(state["depth"], 0);
        assert_eq!(state["spore_id"], "seed");
        assert!(state["children"].as_array().unwrap().is_empty());
        let script = fs::read_to_string(root.join(BOOTSTRAP_SCRIPT)).unwrap();
        assert!(script.contains("bin/zos-bootstrap"));
        assert!(script.contains("spore --root"));
        assert!(script.contains("--max-depth 0"));
        assert!(script.contains("--branching 2"));
        assert!(root.join(SPORE_BIN_REL).is_file());
        let on_disk = read_state(&root).unwrap();
        assert_eq!(on_disk["status"], "bootstrapped");
        let inspected = inspect_target(&root).unwrap();
        assert_eq!(inspected["spore_count"], 1);
        assert_eq!(inspected["max_depth_seen"], 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_operation_is_reported() {
        let err = run(&PluginConfig::default(), "nope", "{}").unwrap_err();
        assert!(err.contains("unknown operation"));
    }
}
