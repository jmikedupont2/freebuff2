//! ZOS FFI plugin for PlantUML rendering on Rust engines.
//!
//! The plugin wraps two Rust renderers:
//! - `core`   — the `plantuml-core` crate (default, MIT, small).
//! - `little` — the `plantuml-little` crate (byte-parity goal with Java
//!   PlantUML, broader diagram-family coverage).
//!
//! Both render PlantUML source to SVG without Java and without a JVM. C4
//! diagrams come from the bundled PlantUML stdlib.
//!
//! Operations:
//! - `render`        — render one PlantUML source (or file) to SVG.
//! - `render_blocks` — extract every ```plantuml / ```puml fenced block from
//!   Markdown (or a file) and render each block to SVG.
//! - `blocks`        — extract the PlantUML blocks without rendering.
//! - `config` / `about` / `status` / `tile` — metadata and engine info.
//!
//! Inputs accept an optional `"engine": "core" | "little"` field. The default
//! engine is `core`.

use std::env;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_void};

use serde_json::{json, Map, Value};

const NAME: &str = "zos-plantuml";
const VERSION: &str = "0.1.0";
const DESCRIPTION: &str = "zos-plantuml — Rust PlantUML renderer plugin: render C4, sequence, component and class diagrams to SVG with plantuml-core or plantuml-little (no Java)";
const ENGINE: &str = "plantuml-core";
const ENGINE_VERSION: &str = "0.6.1";
const LITTLE_ENGINE: &str = "plantuml-little";
const LITTLE_VERSION: &str = "1.2026.2-4";
const OPERATIONS: &[&str] = &[
    "status",
    "about",
    "tile",
    "config",
    "render",
    "render_blocks",
    "blocks",
];
const MAX_SOURCE_BYTES: usize = 1_048_576;

#[derive(Clone, Debug)]
pub struct PluginConfig {
    max_source_bytes: usize,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            max_source_bytes: MAX_SOURCE_BYTES,
        }
    }
}

fn input_object(input: &str) -> Result<Map<String, Value>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("input is not JSON: {e}"))?;
    match value {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(Map::new()),
        other => Err(format!("input must be a JSON object, got {other}")),
    }
}

fn config_value() -> Value {
    json!({
        "engine": ENGINE,
        "engine_version": ENGINE_VERSION,
        "engines": [
            {
                "key": "core",
                "name": ENGINE,
                "version": ENGINE_VERSION,
                "default": true,
                "java_required": false,
            },
            {
                "key": "little",
                "name": LITTLE_ENGINE,
                "version": LITTLE_VERSION,
                "default": false,
                "java_required": false,
            },
        ],
        "format": "svg",
        "java_required": false,
        "stdlib": "bundled",
        "max_source_bytes": MAX_SOURCE_BYTES,
    })
}

fn engine_key(raw: Option<&str>) -> Result<&'static str, String> {
    match raw.unwrap_or("core").trim().to_ascii_lowercase().as_str() {
        "" | "default" | "core" | "plantuml-core" => Ok("core"),
        "little" | "plantuml-little" => Ok("little"),
        other => Err(format!(
            "unknown engine '{other}' (expected one of: core, little)"
        )),
    }
}

fn engine_name(key: &str) -> &'static str {
    if key == "little" {
        LITTLE_ENGINE
    } else {
        ENGINE
    }
}

fn engine_version(key: &str) -> &'static str {
    if key == "little" {
        LITTLE_VERSION
    } else {
        ENGINE_VERSION
    }
}

fn nonempty<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn read_input_text(
    map: &Map<String, Value>,
    key: &str,
    file_key: &str,
    limit: usize,
) -> Result<String, String> {
    if let Some(text) = map.get(key).and_then(Value::as_str) {
        if text.len() > limit {
            return Err(format!(
                "{key} is too large ({} bytes, max {limit})",
                text.len()
            ));
        }
        return Ok(text.to_string());
    }
    if let Some(path) = nonempty(map, file_key).or_else(|| nonempty(map, "path")) {
        let path = expand_home(path);
        let meta = fs::metadata(&path)
            .map_err(|e| format!("could not stat {path}: {e}"))?;
        if meta.len() as usize > limit {
            return Err(format!(
                "{path} is too large ({} bytes, max {limit})",
                meta.len()
            ));
        }
        return fs::read_to_string(&path)
            .map_err(|e| format!("could not read {path}: {e}"));
    }
    Err(format!("input requires an inline string '{key}' or a file '{file_key}'/'path'"))
}

fn expand_home(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return format!("{}/{}", home.trim_end_matches('/'), rest);
        }
    }
    path.to_string()
}

#[derive(Clone, Debug)]
pub struct PumlBlock {
    pub title: String,
    pub src: String,
}

fn block_title(src: &str) -> String {
    let first = src.lines().next().unwrap_or("").trim();
    if let Some(rest) = first.strip_prefix("@startuml") {
        let name = rest.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    "diagram".to_string()
}

/// Extract every ```plantuml / ```puml fenced block from Markdown text.
pub fn extract_blocks(markdown: &str) -> Vec<PumlBlock> {
    let mut blocks = Vec::new();
    let mut lines = markdown.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let info = match trimmed.strip_prefix("```") {
            Some(info) => info.trim().to_ascii_lowercase(),
            None => continue,
        };
        let is_puml = info == "plantuml" || info == "puml";
        let mut body = String::new();
        let mut closed = false;
        for body_line in lines.by_ref() {
            if body_line.trim_start().starts_with("```") {
                closed = true;
                break;
            }
            body.push_str(body_line);
            body.push('\n');
        }
        if is_puml && closed {
            let src = body.trim_matches('\n').to_string();
            if src.trim().is_empty() {
                continue;
            }
            let title = block_title(&src);
            blocks.push(PumlBlock { title, src });
        }
    }
    blocks
}

fn render_one(engine: &str, src: &str) -> Result<String, String> {
    if engine == "little" {
        plantuml_little::convert(src)
            .map_err(|e| format!("plantuml-little render failed: {e}"))
    } else {
        plantuml_core::render(src).map_err(|e| format!("plantuml-core render failed: {e}"))
    }
}

fn operation_render(config: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    let engine = engine_key(nonempty(map, "engine"))?;
    let src = read_input_text(map, "source", "source_path", config.max_source_bytes)?;
    if src.trim().is_empty() {
        return Err("render requires a non-empty 'source'".to_string());
    }
    let svg = render_one(engine, &src)?;
    Ok(json!({
        "ok": true,
        "engine": engine_name(engine),
        "engine_version": engine_version(engine),
        "format": "svg",
        "bytes": svg.len(),
        "java_required": false,
        "svg": svg,
    }))
}

fn operation_blocks(config: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    let markdown = read_input_text(map, "markdown", "markdown_path", config.max_source_bytes)?;
    let blocks = extract_blocks(&markdown);
    let items: Vec<Value> = blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            json!({
                "index": index,
                "title": block.title,
                "bytes": block.src.len(),
                "src": block.src,
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "engine": ENGINE,
        "count": items.len(),
        "blocks": items,
    }))
}

fn operation_render_blocks(config: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    let engine = engine_key(nonempty(map, "engine"))?;
    let markdown = read_input_text(map, "markdown", "markdown_path", config.max_source_bytes)?;
    let blocks = extract_blocks(&markdown);
    let mut diagrams = Vec::with_capacity(blocks.len());
    let mut rendered = 0usize;
    let mut failed = 0usize;
    for (index, block) in blocks.iter().enumerate() {
        match render_one(engine, &block.src) {
            Ok(svg) => {
                rendered += 1;
                diagrams.push(json!({
                    "index": index,
                    "title": block.title,
                    "bytes": svg.len(),
                    "svg": svg,
                }));
            }
            Err(error) => {
                failed += 1;
                diagrams.push(json!({
                    "index": index,
                    "title": block.title,
                    "error": error,
                }));
            }
        }
    }
    Ok(json!({
        "ok": failed == 0,
        "engine": engine_name(engine),
        "engine_version": engine_version(engine),
        "format": "svg",
        "java_required": false,
        "count": diagrams.len(),
        "rendered": rendered,
        "failed": failed,
        "diagrams": diagrams,
    }))
}

fn run(config: &PluginConfig, operation: &str, input: &str) -> Result<Value, String> {
    let op = operation.trim().to_ascii_lowercase();
    let map = input_object(input)?;
    match op.as_str() {
        "about" | "status" => Ok(json!({
            "ok": true,
            "plugin": NAME,
            "version": VERSION,
            "description": DESCRIPTION,
            "engine": "rust (cdylib C ABI)",
            "operations": OPERATIONS,
            "config": config_value(),
            "integration": {
                "pipelight": "pipelight run repo-manager",
                "manifest": "deploy/zos-plantuml.manifest.json",
                "tile": "gui2proof-pipeline",
            },
        })),
        "tile" => Ok(json!({
            "ok": true,
            "tile": "gui2proof-pipeline",
            "title": "gui2proof pipeline — C4 design",
            "engine": "rust/zos-ffi",
            "renderer": format!("{ENGINE} {ENGINE_VERSION}"),
            "java_required": false,
            "actions": ["render", "render_blocks", "blocks"],
        })),
        "config" => Ok(json!({
            "ok": true,
            "config": config_value(),
        })),
        "render" => operation_render(config, &map),
        "render_blocks" => operation_render_blocks(config, &map),
        "blocks" => operation_blocks(config, &map),
        other => Err(format!(
            "unknown operation '{other}' (expected one of: {})",
            OPERATIONS.join(", ")
        )),
    }
}

// ------------------------------------------------------------------- FFI

const NAME_C: &[u8] = b"zos-plantuml\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-plantuml \xe2\x80\x94 Rust PlantUML renderer plugin: render C4, sequence, component and class diagrams to SVG with plantuml-core or plantuml-little (no Java)\0";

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
pub extern "C" fn zos_plugin_init(_config_json: *const c_char) -> *mut c_void {
    let result = std::panic::catch_unwind(|| PluginConfig {
        max_source_bytes: MAX_SOURCE_BYTES,
    });
    match result {
        Ok(config) => Box::into_raw(Box::new(config)) as *mut c_void,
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

    const C4: &str = "@startuml C4_Level_1_Context\n\
actor \"Engineer\" as user\n\
rectangle \"Pastebin\" as pb\n\
database \"Shmem\" as shm\n\
user --> pb : reads\n\
pb --> shm : stores\n\
@enduml";

    #[test]
    fn about_reports_no_java() {
        let cfg = PluginConfig::default();
        let about = run(&cfg, "about", "{}").unwrap();
        assert_eq!(about["plugin"], NAME);
        assert_eq!(about["config"]["java_required"], false);
        assert_eq!(about["config"]["engine"], ENGINE);
        let ops = about["operations"].as_array().unwrap();
        for expected in ["render", "render_blocks", "blocks"] {
            assert!(ops.iter().any(|v| v == expected), "missing {expected}");
        }
    }

    #[test]
    fn render_c4_without_java() {
        let cfg = PluginConfig::default();
        let payload = json!({"source": C4}).to_string();
        let result = run(&cfg, "render", &payload).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["java_required"], false);
        let svg = result["svg"].as_str().unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("Engineer"));
    }

    #[test]
    fn render_blocks_from_markdown() {
        let markdown = format!("# Design\n\nprose\n\n```plantuml\n{C4}\n```\n\n```puml\n@startuml A\nA -> B : hi\n@enduml\n```\n");
        let cfg = PluginConfig::default();
        let payload = json!({"markdown": markdown}).to_string();
        let result = run(&cfg, "render_blocks", &payload).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["count"], 2);
        assert_eq!(result["rendered"], 2);
        assert_eq!(result["diagrams"][0]["title"], "C4_Level_1_Context");
        assert!(result["diagrams"][0]["svg"].as_str().unwrap().contains("<svg"));
        assert_eq!(result["diagrams"][1]["title"], "A");
    }

    #[test]
    fn render_c4_with_little_engine() {
        let cfg = PluginConfig::default();
        let payload = json!({"source": C4, "engine": "little"}).to_string();
        let result = run(&cfg, "render", &payload).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["engine"], LITTLE_ENGINE);
        assert_eq!(result["engine_version"], LITTLE_VERSION);
        let svg = result["svg"].as_str().unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.len() > 500);
    }

    #[test]
    fn unknown_engine_is_reported() {
        let cfg = PluginConfig::default();
        let payload = json!({"source": C4, "engine": "java"}).to_string();
        let err = run(&cfg, "render", &payload).unwrap_err();
        assert!(err.contains("unknown engine"));
    }

    #[test]
    fn extract_blocks_skips_other_languages() {
        let markdown = "```rust\nfn main() {}\n```\n\n```puml\n@startuml X\nA -> B\n@enduml\n```\n";
        let blocks = extract_blocks(markdown);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].title, "X");
    }

    #[test]
    fn unknown_operation_is_reported() {
        let err = run(&PluginConfig::default(), "nope", "{}").unwrap_err();
        assert!(err.contains("unknown operation"));
    }
}
