//! ZOS FFI plugin for the Nora cargo registry workflow.
//!
//! The plugin exposes the Nora publishing code that previously lived only in
//! shell scripts as a standard `zos_plugin_*` C-ABI cdylib:
//!
//! - `health`  — GET `/health` from the configured Nora endpoint.
//! - `index`   — inspect a crate entry in the sparse `/cargo/index/` registry.
//! - `package` — run `cargo package` and copy the `.crate` + metadata to `out_dir`.
//! - `publish` — publish to Nora, skipping versions already in the index unless `force`.
//! - `release` — `package` followed by `publish`.
//! - `config`  — show effective non-secret configuration.
//! - `about` / `status` / `tile` — plugin metadata.

use std::env;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Map, Value};

const NAME: &str = "zos-nora";
const VERSION: &str = "0.1.0";
const DESCRIPTION: &str = "zos-nora — Nora cargo registry plugin: health, sparse index, package, publish, and release";
const OPERATIONS: &[&str] = &[
    "status",
    "about",
    "tile",
    "config",
    "health",
    "index",
    "package",
    "publish",
    "release",
];

const DEFAULT_NORA_URL: &str = "http://127.0.0.1:4000";
const DEFAULT_NORA_PUBLIC_URL: &str = "https://solana.solfunmeme.com/nora";
const DEFAULT_NORA_INDEX: &str = "sparse+https://solana.solfunmeme.com/nora/cargo/index/";

#[derive(Clone, Debug)]
pub struct PluginConfig {
    root: PathBuf,
    manifest: PathBuf,
    out_dir: PathBuf,
    nora_url: String,
    nora_public_url: String,
    nora_index: String,
    cargo: Option<String>,
    token: Option<String>,
}

impl Default for PluginConfig {
    fn default() -> Self {
        let root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            manifest: root.join("crates/zos-repo-manager/Cargo.toml"),
            out_dir: root.join("publish"),
            root,
            nora_url: DEFAULT_NORA_URL.to_string(),
            nora_public_url: DEFAULT_NORA_PUBLIC_URL.to_string(),
            nora_index: DEFAULT_NORA_INDEX.to_string(),
            cargo: None,
            token: None,
        }
    }
}

fn nonempty_str<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn resolve_path(base: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

fn apply_map(cfg: &mut PluginConfig, map: &Map<String, Value>) {
    let old_root = cfg.root.clone();
    if let Some(root) = nonempty_str(map, "root") {
        cfg.root = resolve_path(&old_root, root);
        if !map.contains_key("manifest") {
            cfg.manifest = cfg.root.join("crates/zos-repo-manager/Cargo.toml");
        }
        if !map.contains_key("out_dir") {
            cfg.out_dir = cfg.root.join("publish");
        }
    }
    if let Some(manifest) = nonempty_str(map, "manifest") {
        cfg.manifest = resolve_path(&cfg.root, manifest);
    }
    if let Some(out_dir) = nonempty_str(map, "out_dir") {
        cfg.out_dir = resolve_path(&cfg.root, out_dir);
    }
    if let Some(url) = nonempty_str(map, "nora_url") {
        cfg.nora_url = url.trim_end_matches('/').to_string();
    }
    if let Some(url) = nonempty_str(map, "nora_public_url") {
        cfg.nora_public_url = url.trim_end_matches('/').to_string();
    }
    if let Some(index) = nonempty_str(map, "nora_index") {
        cfg.nora_index = index.to_string();
    }
    if let Some(cargo) = nonempty_str(map, "cargo") {
        cfg.cargo = Some(cargo.to_string());
    }
    if let Some(token) = nonempty_str(map, "token").or_else(|| nonempty_str(map, "nora_token")) {
        cfg.token = Some(token.to_string());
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

fn config_value(cfg: &PluginConfig) -> Value {
    json!({
        "root": cfg.root.to_string_lossy(),
        "manifest": cfg.manifest.to_string_lossy(),
        "out_dir": cfg.out_dir.to_string_lossy(),
        "nora_url": cfg.nora_url,
        "nora_public_url": cfg.nora_public_url,
        "nora_index": cfg.nora_index,
        "cargo": cfg.cargo,
        "token_set": cfg.token.is_some(),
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

fn cargo_bin(cfg: &PluginConfig) -> String {
    cfg.cargo
        .clone()
        .or_else(|| env::var("CARGO").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "cargo".to_string())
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

struct CrateMeta {
    name: String,
    version: String,
    target_dir: PathBuf,
}

fn crate_meta(cfg: &PluginConfig) -> Result<CrateMeta, String> {
    let out = Command::new(cargo_bin(cfg))
        .current_dir(&cfg.root)
        .arg("metadata")
        .arg("--manifest-path")
        .arg(&cfg.manifest)
        .args(["--format-version", "1", "--no-deps"])
        .output()
        .map_err(|e| format!("could not run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata failed: {}", combined_output(&out)));
    }
    let value: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("cargo metadata returned invalid JSON: {e}"))?;
    let packages = value
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| "cargo metadata has no packages array".to_string())?;
    let wanted = fs::canonicalize(&cfg.manifest).unwrap_or_else(|_| cfg.manifest.clone());
    let package = packages
        .iter()
        .find(|pkg| {
            let manifest = pkg
                .get("manifest_path")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let path = Path::new(manifest);
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()) == wanted
                || path == cfg.manifest.as_path()
        })
        .ok_or_else(|| format!("manifest {} is not a cargo package", cfg.manifest.display()))?;
    let name = package
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "cargo package has no name".to_string())?
        .to_string();
    let version = package
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| "cargo package has no version".to_string())?
        .to_string();
    let target_dir = value
        .get("target_directory")
        .and_then(Value::as_str)
        .ok_or_else(|| "cargo metadata has no target_directory".to_string())?;
    Ok(CrateMeta {
        name,
        version,
        target_dir: PathBuf::from(target_dir),
    })
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .map_err(|e| format!("could not run sha256sum: {e}"))?;
    if !out.status.success() {
        return Err(format!("sha256sum failed: {}", combined_output(&out)));
    }
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .map(str::to_string)
        .ok_or_else(|| "sha256sum returned no digest".to_string())
}

fn now_iso() -> String {
    Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn index_rel(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let first: String = chars.iter().take(2).collect();
    let second: String = chars.iter().skip(2).take(2).collect();
    format!("{first}/{second}/{lower}")
}

fn http_get(url: &str) -> Result<(u16, String), String> {
    let out = Command::new("curl")
        .args(["-sS", "-m", "20", "-w", "\n%{http_code}", url])
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl failed for {url}: {}", combined_output(&out)));
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, code_text) = text
        .rsplit_once('\n')
        .ok_or_else(|| format!("curl returned no HTTP status for {url}"))?;
    let code = code_text
        .trim()
        .parse::<u16>()
        .map_err(|_| format!("curl returned invalid HTTP status '{code_text}' for {url}"))?;
    Ok((code, body.to_string()))
}

fn index_info(
    cfg: &PluginConfig,
    name: &str,
    version: Option<&str>,
) -> Result<(String, u16, bool, Vec<String>), String> {
    let url = format!(
        "{}/cargo/index/{}",
        cfg.nora_url.trim_end_matches('/'),
        index_rel(name)
    );
    let (code, body) = http_get(&url)?;
    if code != 200 && code != 404 {
        return Err(format!("Nora index returned HTTP {code} for {url}"));
    }
    let mut versions = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            if let Some(vers) = value.get("vers").and_then(Value::as_str) {
                versions.push(vers.to_string());
            }
        }
    }
    let indexed = match version {
        Some(wanted) => versions.iter().any(|v| v == wanted),
        None => code == 200 && !versions.is_empty(),
    };
    Ok((url, code, indexed, versions))
}

fn crate_name_version(
    cfg: &PluginConfig,
    map: &Map<String, Value>,
) -> Result<(String, Option<String>), String> {
    let name = match nonempty_str(map, "name").or_else(|| nonempty_str(map, "crate")) {
        Some(name) => name.to_string(),
        None => crate_meta(cfg)?.name,
    };
    let version = nonempty_str(map, "version")
        .map(str::to_string)
        .or_else(|| crate_meta(cfg).ok().map(|meta| meta.version));
    Ok((name, version))
}

fn package_crate(cfg: &PluginConfig) -> Result<Value, String> {
    let meta = crate_meta(cfg)?;
    let out = Command::new(cargo_bin(cfg))
        .current_dir(&cfg.root)
        .arg("package")
        .arg("--manifest-path")
        .arg(&cfg.manifest)
        .args(["--allow-dirty", "--no-verify"])
        .output()
        .map_err(|e| format!("could not run cargo package: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo package failed: {}", combined_output(&out)));
    }
    let crate_file = format!("{}-{}.crate", meta.name, meta.version);
    let source = meta.target_dir.join("package").join(&crate_file);
    if !source.is_file() {
        return Err(format!(
            "cargo package did not create {}",
            source.display()
        ));
    }
    fs::create_dir_all(&cfg.out_dir)
        .map_err(|e| format!("could not create {}: {e}", cfg.out_dir.display()))?;
    let dest = cfg.out_dir.join(&crate_file);
    fs::copy(&source, &dest)
        .map_err(|e| format!("could not copy crate to {}: {e}", dest.display()))?;
    let bytes = fs::metadata(&dest)
        .map_err(|e| format!("could not stat {}: {e}", dest.display()))?
        .len();
    let sha = sha256_file(&dest)?;
    let record = json!({
        "name": meta.name,
        "version": meta.version,
        "packaged_at": now_iso(),
        "crate": crate_file,
        "crate_path": dest.to_string_lossy(),
        "crate_bytes": bytes,
        "crate_sha256": sha,
        "nora_index": cfg.nora_index,
        "nora_api": format!("{}/cargo/api/v1/crates/{}/{}/download", cfg.nora_url.trim_end_matches('/'), meta.name, meta.version),
        "nora_public_download": format!("{}/cargo/api/v1/crates/{}/{}/download", cfg.nora_public_url.trim_end_matches('/'), meta.name, meta.version),
        "manifest": cfg.manifest.to_string_lossy(),
        "root": cfg.root.to_string_lossy(),
    });
    let latest_path = cfg.out_dir.join(format!("{}-latest.json", meta.name));
    let pretty = serde_json::to_string_pretty(&record)
        .map_err(|e| format!("could not encode package metadata: {e}"))?;
    fs::write(&latest_path, pretty + "\n")
        .map_err(|e| format!("could not write {}: {e}", latest_path.display()))?;
    Ok(json!({
        "ok": true,
        "crate": record,
        "latest_json": latest_path.to_string_lossy(),
    }))
}

fn publish_crate(cfg: &PluginConfig, force: bool) -> Result<Value, String> {
    let meta = crate_meta(cfg)?;
    let (index_url, status_code, indexed, versions) = index_info(cfg, &meta.name, Some(&meta.version))?;
    let public_download = format!(
        "{}/cargo/api/v1/crates/{}/{}/download",
        cfg.nora_public_url.trim_end_matches('/'),
        meta.name,
        meta.version
    );
    if indexed && !force {
        return Ok(json!({
            "ok": true,
            "published": false,
            "skipped": true,
            "reason": "version already indexed in Nora",
            "name": meta.name,
            "version": meta.version,
            "index_url": index_url,
            "status_code": status_code,
            "versions": versions,
            "nora_public_download": public_download,
        }));
    }
    let mut command = Command::new(cargo_bin(cfg));
    command
        .current_dir(&cfg.root)
        .arg("--config")
        .arg(format!("registries.nora.index=\"{}\"", cfg.nora_index))
        .arg("publish")
        .arg("--manifest-path")
        .arg(&cfg.manifest)
        .args(["--registry", "nora", "--allow-dirty", "--no-verify"]);
    if let Some(token) = &cfg.token {
        command.env("CARGO_REGISTRIES_NORA_TOKEN", token);
    }
    let out = command
        .output()
        .map_err(|e| format!("could not run cargo publish: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo publish failed: {}", combined_output(&out)));
    }
    Ok(json!({
        "ok": true,
        "published": true,
        "skipped": false,
        "name": meta.name,
        "version": meta.version,
        "index_url": index_url,
        "status_code": status_code,
        "nora_public_download": public_download,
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
            "engine": "rust (cdylib C ABI)",
            "operations": OPERATIONS,
            "config": config_value(&call_config),
            "integration": {
                "script": "tools/publish-repo-manager.sh",
                "pipelight": "pipelight run repo-manager",
                "manifest": "deploy/zos-nora.manifest.json",
            },
        })),
        "tile" => Ok(json!({
            "ok": true,
            "tile": "nora",
            "title": "Nora cargo registry",
            "engine": "rust/zos-ffi",
            "actions": ["health", "index", "package", "publish", "release"],
            "index": format!("{}/cargo/index/", call_config.nora_url.trim_end_matches('/')),
            "health": format!("{}/health", call_config.nora_url.trim_end_matches('/')),
        })),
        "config" => Ok(json!({
            "ok": true,
            "config": config_value(&call_config),
        })),
        "health" => {
            let url = format!("{}/health", call_config.nora_url.trim_end_matches('/'));
            let (code, body) = http_get(&url)?;
            let health = serde_json::from_str::<Value>(&body).unwrap_or(Value::String(body));
            Ok(json!({
                "ok": code == 200,
                "status_code": code,
                "url": url,
                "health": health,
            }))
        }
        "index" => {
            let (name, version) = crate_name_version(&call_config, &map)?;
            let (url, code, indexed, versions) =
                index_info(&call_config, &name, version.as_deref())?;
            Ok(json!({
                "ok": true,
                "name": name,
                "version": version,
                "index_url": url,
                "status_code": code,
                "indexed": indexed,
                "versions": versions,
            }))
        }
        "package" => package_crate(&call_config),
        "publish" => {
            let force = map.get("force").and_then(Value::as_bool).unwrap_or(false);
            publish_crate(&call_config, force)
        }
        "release" => {
            let force = map.get("force").and_then(Value::as_bool).unwrap_or(false);
            let package = package_crate(&call_config)?;
            let publish = publish_crate(&call_config, force)?;
            let ok = publish.get("ok").and_then(Value::as_bool).unwrap_or(false);
            Ok(json!({
                "ok": ok,
                "package": package,
                "publish": publish,
            }))
        }
        other => Err(format!(
            "unknown operation '{other}' (expected one of: {})",
            OPERATIONS.join(", ")
        )),
    }
}

// ------------------------------------------------------------------- FFI

const NAME_C: &[u8] = b"zos-nora\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-nora \xe2\x80\x94 Nora cargo registry plugin: health, sparse index, package, publish, and release\0";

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

    #[test]
    fn about_and_config_hide_token() {
        let cfg = build_config(
            r#"{"root":"/tmp/freebuff2-nora-test","nora_url":"http://127.0.0.1:4000/","token":"super-secret"}"#,
        )
        .unwrap();
        assert_eq!(cfg.manifest, PathBuf::from("/tmp/freebuff2-nora-test/crates/zos-repo-manager/Cargo.toml"));
        let about = run(&cfg, "about", "{}").unwrap();
        assert_eq!(about["plugin"], NAME);
        assert_eq!(about["config"]["token_set"], true);
        assert!(!about.to_string().contains("super-secret"));
        let config = run(&cfg, "config", "{}").unwrap();
        assert!(!config.to_string().contains("super-secret"));
        assert_eq!(config["config"]["nora_url"], "http://127.0.0.1:4000");
        let ops = about["operations"].as_array().unwrap();
        for expected in ["health", "index", "package", "publish", "release"] {
            assert!(ops.iter().any(|v| v == expected), "missing {expected}");
        }
    }

    #[test]
    fn index_relative_path_matches_cargo_layout() {
        assert_eq!(index_rel("zos-repo-manager"), "zo/s-/zos-repo-manager");
        assert_eq!(index_rel("ZOS-NORA"), "zo/s-/zos-nora");
        assert_eq!(index_rel("a"), "a//a");
    }

    #[test]
    fn input_overrides_manifest_and_out_dir() {
        let cfg = build_config("{}").unwrap();
        let overridden = config_with_input(
            &cfg,
            &json!({"manifest":"crates/zos-nora/Cargo.toml","out_dir":"/tmp/nora-out"})
                .as_object()
                .unwrap()
                .clone(),
        );
        assert_eq!(overridden.manifest, cfg.root.join("crates/zos-nora/Cargo.toml"));
        assert_eq!(overridden.out_dir, PathBuf::from("/tmp/nora-out"));
    }

    #[test]
    fn unknown_operation_is_reported() {
        let err = run(&PluginConfig::default(), "nope", "{}").unwrap_err();
        assert!(err.contains("unknown operation"));
    }
}
