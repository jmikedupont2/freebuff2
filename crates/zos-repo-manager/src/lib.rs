//! ZOS FFI plugin for the freebuff2 repository manager.
//!
//! The native `ipfs-public serve` board and this plugin share the exact same
//! implementation in `repo_manager.rs`: list repos with sizes, fetch remotes,
//! manage branches/stashes/worktrees, and scan or prune ignored large files.
//! The plugin exposes the standard `zos_plugin_*` lifecycle ABI used by
//! `zos-cli`/`zos-server`.

use std::collections::HashMap;
use std::env;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::path::PathBuf;

use serde_json::{json, Map, Value};

mod repo_manager;

const NAME: &str = "zos-repo-manager";
const VERSION: &str = "0.1.0";
const DESCRIPTION: &str = "zos-repo-manager — local git repository manager: view/fetch repos, sizes, branches, stashes, worktrees, scan/prune ignored large files";
const OPERATIONS: &[&str] = &[
    "status",
    "about",
    "tile",
    "list",
    "fetch",
    "branches",
    "stash",
    "scan",
    "prune",
    "worktrees",
];

// The shared repo_manager module expects these host types from its parent
// module. They mirror the native `ipfs-public` server's tiny HTTP/RPC types.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Serve,
}

struct Config {
    #[allow(dead_code)]
    mode: Mode,
    #[allow(dead_code)]
    assets_dir: PathBuf,
    #[allow(dead_code)]
    state_dir: Option<PathBuf>,
    repos_dirs: Vec<PathBuf>,
    worktrees_dir: PathBuf,
}

struct Request {
    method: String,
    #[allow(dead_code)]
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct Response {
    status: u16,
    #[allow(dead_code)]
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            headers: vec![(
                "Content-Type".to_string(),
                "application/json; charset=utf-8".to_string(),
            )],
            body: serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PluginConfig {
    repos_dirs: Vec<PathBuf>,
    worktrees_dir: PathBuf,
    default_repo: Option<String>,
    patterns: Vec<String>,
    min_bytes: Option<u64>,
}

impl Default for PluginConfig {
    fn default() -> Self {
        let repos_dirs = default_repos_dirs();
        let worktrees_dir = default_worktrees_dir(&repos_dirs);
        Self {
            repos_dirs,
            worktrees_dir,
            default_repo: None,
            patterns: Vec::new(),
            min_bytes: None,
        }
    }
}

fn default_repos_dirs() -> Vec<PathBuf> {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut dirs = vec![cwd.clone()];
    if cwd.join(".git").exists() {
        if let Some(parent) = cwd.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    dirs
}

fn default_worktrees_dir(repos_dirs: &[PathBuf]) -> PathBuf {
    let first = repos_dirs
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));
    let first = std::fs::canonicalize(&first).unwrap_or(first);
    let base = if first.join(".git").exists() {
        first.parent().map(PathBuf::from).unwrap_or_else(|| first.clone())
    } else {
        first
    };
    base.join("freebuff2-worktrees")
}

fn patterns_from_value(value: &Value) -> Option<Vec<String>> {
    let raw: Vec<String> = match value {
        Value::String(text) => text
            .lines()
            .flat_map(|line| line.split(','))
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect(),
        _ => return None,
    };
    Some(raw)
}

fn min_bytes_from_value(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn build_config(raw: &str) -> Result<PluginConfig, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(PluginConfig::default());
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|e| format!("config is not JSON: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "config is not an object".to_string())?;

    let mut repos_dirs = Vec::new();
    if let Some(dir) = obj.get("repos_dir").and_then(Value::as_str) {
        if !dir.trim().is_empty() {
            repos_dirs.push(PathBuf::from(dir));
        }
    }
    if let Some(items) = obj.get("repos_dirs").and_then(Value::as_array) {
        for item in items {
            if let Some(dir) = item.as_str() {
                if !dir.trim().is_empty() {
                    repos_dirs.push(PathBuf::from(dir));
                }
            }
        }
    }
    if repos_dirs.is_empty() {
        repos_dirs = default_repos_dirs();
    }
    let worktrees_dir = obj
        .get("worktrees_dir")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_worktrees_dir(&repos_dirs));
    let default_repo = obj
        .get("default_repo")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let patterns = obj
        .get("patterns")
        .and_then(patterns_from_value)
        .unwrap_or_default();
    let min_bytes = obj.get("min_bytes").and_then(min_bytes_from_value);

    Ok(PluginConfig {
        repos_dirs,
        worktrees_dir,
        default_repo,
        patterns,
        min_bytes,
    })
}

fn config_with_input(config: &PluginConfig, map: &Map<String, Value>) -> PluginConfig {
    let mut cfg = config.clone();
    if let Some(items) = map.get("repos_dirs").and_then(Value::as_array) {
        let dirs: Vec<PathBuf> = items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
        if !dirs.is_empty() {
            cfg.repos_dirs = dirs;
        }
    } else if let Some(dir) = map.get("repos_dir").and_then(Value::as_str) {
        if !dir.trim().is_empty() {
            cfg.repos_dirs = vec![PathBuf::from(dir)];
        }
    }
    if let Some(dir) = map.get("worktrees_dir").and_then(Value::as_str) {
        if !dir.trim().is_empty() {
            cfg.worktrees_dir = PathBuf::from(dir);
        }
    }
    if let Some(repo) = map.get("default_repo").and_then(Value::as_str) {
        if !repo.trim().is_empty() {
            cfg.default_repo = Some(repo.trim().to_string());
        }
    }
    if let Some(patterns) = map.get("patterns").and_then(patterns_from_value) {
        if !patterns.is_empty() {
            cfg.patterns = patterns;
        }
    }
    if let Some(min_bytes) = map.get("min_bytes").and_then(min_bytes_from_value) {
        cfg.min_bytes = Some(min_bytes);
    }
    cfg
}

fn repo_config(config: &PluginConfig) -> Config {
    Config {
        mode: Mode::Serve,
        assets_dir: PathBuf::new(),
        state_dir: None,
        repos_dirs: config.repos_dirs.clone(),
        worktrees_dir: config.worktrees_dir.clone(),
    }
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

fn list_value(cfg: &Config) -> Result<Value, String> {
    let req = Request {
        method: "GET".to_string(),
        target: "/api/repos".to_string(),
        headers: HashMap::new(),
        body: Vec::new(),
    };
    let resp = repo_manager::handle(cfg, &req, "/api/repos", &HashMap::new());
    let value: Value = serde_json::from_slice(&resp.body)
        .map_err(|e| format!("repository list returned invalid JSON: {e}"))?;
    if resp.status >= 400 {
        let msg = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("could not list repositories");
        return Err(msg.to_string());
    }
    Ok(value)
}

fn run(config: &PluginConfig, operation: &str, input: &str) -> Result<Value, String> {
    let op = operation.trim().to_ascii_lowercase();
    let map = input_object(input)?;
    let call_config = config_with_input(config, &map);
    match op.as_str() {
        "about" | "status" => {
            let repos_dirs: Vec<String> = call_config
                .repos_dirs
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            Ok(json!({
                "ok": true,
                "plugin": NAME,
                "version": VERSION,
                "description": DESCRIPTION,
                "engine": "rust (native cdylib + native server)",
                "operations": OPERATIONS,
                "config": {
                    "repos_dirs": repos_dirs,
                    "worktrees_dir": call_config.worktrees_dir.to_string_lossy(),
                    "default_repo": call_config.default_repo,
                    "patterns": call_config.patterns,
                    "min_bytes": call_config.min_bytes,
                },
                "integration": {
                    "server": "ipfs-public serve --repos-dir <dir>",
                    "board": "/selfhost (Repos tab)",
                    "nora": "cargo add zos-repo-manager --registry nora",
                    "page": "/repo-manager"
                },
            }))
        }
        "tile" => Ok(json!({
            "ok": true,
            "tile": "repo-manager",
            "title": "Local git repository manager",
            "engine": "rust/zos-ffi",
            "actions": ["list", "fetch", "branches", "stash", "scan", "prune", "worktrees"],
            "board": "/selfhost",
            "page": "/repo-manager",
        })),
        _ => {
            let (method, path) = match op.as_str() {
                "list" => ("GET", "/api/repos"),
                "fetch" => ("POST", "/api/repos/fetch"),
                "branches" | "branch" => ("POST", "/api/repos/branches"),
                "stash" | "stashes" => ("POST", "/api/repos/stash"),
                "scan" => ("POST", "/api/repos/scan"),
                "prune" => ("POST", "/api/repos/prune"),
                "worktrees" | "worktree" => ("POST", "/api/repos/worktrees"),
                other => {
                    return Err(format!(
                        "unknown operation '{other}' (expected one of: {})",
                        OPERATIONS.join(", ")
                    ))
                }
            };
            let cfg = repo_config(&call_config);
            let mut body = map;
            if method == "POST" {
                let repo_missing = body
                    .get("repo")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true);
                if repo_missing {
                    if let Some(default_repo) = &call_config.default_repo {
                        body.insert("repo".to_string(), json!(default_repo));
                    } else {
                        let listed = list_value(&cfg)?;
                        if let Some(first) = listed
                            .get("repos")
                            .and_then(Value::as_array)
                            .and_then(|repos| repos.first())
                            .and_then(|repo| repo.get("path"))
                            .and_then(Value::as_str)
                        {
                            body.insert("repo".to_string(), json!(first));
                        }
                    }
                }
                if op == "scan" || op == "prune" {
                    let has_patterns = body
                        .get("patterns")
                        .map(|value| match value {
                            Value::String(s) => !s.trim().is_empty(),
                            Value::Array(items) => !items.is_empty(),
                            _ => false,
                        })
                        .unwrap_or(false);
                    if !has_patterns && !call_config.patterns.is_empty() {
                        body.insert("patterns".to_string(), json!(call_config.patterns));
                    }
                    if !body.contains_key("min_bytes") {
                        if let Some(min_bytes) = call_config.min_bytes {
                            body.insert("min_bytes".to_string(), json!(min_bytes));
                        }
                    }
                }
            }
            let payload = if method == "POST" {
                serde_json::to_vec(&Value::Object(body))
                    .map_err(|e| format!("could not encode request: {e}"))?
            } else {
                Vec::new()
            };
            let req = Request {
                method: method.to_string(),
                target: path.to_string(),
                headers: if method == "POST" {
                    HashMap::from([(
                        "content-type".to_string(),
                        "application/json".to_string(),
                    )])
                } else {
                    HashMap::new()
                },
                body: payload,
            };
            let resp = repo_manager::handle(&cfg, &req, path, &HashMap::new());
            let value: Value = serde_json::from_slice(&resp.body).unwrap_or_else(|_| {
                json!({"ok": false, "error": "repository manager returned non-JSON"})
            });
            if resp.status >= 400 {
                let msg = value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("repository action failed");
                Err(msg.to_string())
            } else {
                Ok(value)
            }
        }
    }
}

// ------------------------------------------------------------------- FFI

const NAME_C: &[u8] = b"zos-repo-manager\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-repo-manager \xe2\x80\x94 local git repository manager: view/fetch repos, sizes, branches, stashes, worktrees, scan/prune ignored large files\0";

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
    use std::fs;
    use std::process::Command;

    fn run_git(dir: &std::path::Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn about_lists_operations() {
        let about = run(&PluginConfig::default(), "about", "{}").unwrap();
        assert_eq!(about["plugin"], NAME);
        let ops = about["operations"].as_array().unwrap();
        assert!(ops.iter().any(|v| v == "scan"));
        assert!(ops.iter().any(|v| v == "worktrees"));
    }

    #[test]
    fn list_and_branch_with_input_repos_dir() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = std::env::temp_dir().join(format!(
            "zos-repo-manager-{}-{stamp}",
            std::process::id()
        ));
        let repo = tmp.join("repo");
        fs::create_dir_all(&repo).unwrap();
        run_git(&repo, &["init", "-b", "main"]);
        run_git(&repo, &["config", "user.email", "test@example.com"]);
        run_git(&repo, &["config", "user.name", "Test"]);
        fs::write(repo.join("keep.txt"), "hello\n").unwrap();
        run_git(&repo, &["add", "keep.txt"]);
        run_git(&repo, &["commit", "-m", "init"]);
        let repo_str = fs::canonicalize(&repo).unwrap().to_string_lossy().to_string();

        let list = run(
            &PluginConfig::default(),
            "list",
            &json!({"repos_dirs": [tmp.to_string_lossy()]}).to_string(),
        )
        .unwrap();
        assert_eq!(list["repos"].as_array().unwrap().len(), 1);
        assert_eq!(list["repos"][0]["branch"], "main");

        let created = run(
            &PluginConfig::default(),
            "branches",
            &json!({"repos_dirs": [tmp.to_string_lossy()], "repo": repo_str, "action": "create", "branch": "topic"}).to_string(),
        )
        .unwrap();
        assert!(created["repo"]["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "topic" && b["current"] == true));

        let _ = fs::remove_dir_all(&tmp);
    }
}
