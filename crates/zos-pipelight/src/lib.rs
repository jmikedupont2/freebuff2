//! ZOS FFI plugin for Pipelight pipelines.
//!
//! This cdylib parses `pipelight.toml` and exposes its pipelines through the
//! standard `zos_plugin_*` C ABI:
//!
//! - `pipelines` / `list` — list pipeline names, steps, and commands.
//! - `show`               — show one pipeline.
//! - `validate`           — validate the parsed pipeline config.
//! - `run`                — execute a pipeline (or one step), with `dry_run` and
//!   `continue_on_error` options.
//! - `about` / `status` / `tile` — plugin metadata.

use std::env;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::{json, Map, Value};

const NAME: &str = "zos-pipelight";
const VERSION: &str = "0.1.0";
const DESCRIPTION: &str = "zos-pipelight — Pipelight pipeline plugin: parse pipelight.toml and list/show/validate/run pipelines";
const OPERATIONS: &[&str] = &[
    "status",
    "about",
    "tile",
    "config",
    "pipelines",
    "list",
    "show",
    "validate",
    "run",
];

#[derive(Clone, Debug)]
pub struct PluginConfig {
    root: PathBuf,
    config_path: PathBuf,
    shell: String,
}

impl Default for PluginConfig {
    fn default() -> Self {
        let root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            config_path: root.join("pipelight.toml"),
            root,
            shell: "/bin/sh".to_string(),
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
        if !map.contains_key("config_path") && !map.contains_key("config") {
            cfg.config_path = cfg.root.join("pipelight.toml");
        }
    }
    if let Some(path) = nonempty_str(map, "config_path").or_else(|| nonempty_str(map, "config")) {
        cfg.config_path = resolve_path(&cfg.root, path);
    }
    if let Some(shell) = nonempty_str(map, "shell") {
        cfg.shell = shell.to_string();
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

// ------------------------------------------------------- pipelight.toml parser

#[derive(Clone, Debug, PartialEq)]
struct Step {
    name: String,
    commands: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Pipeline {
    name: String,
    steps: Vec<Step>,
}

fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == '#' {
            return &line[..index];
        }
    }
    line
}

fn parse_quoted(input: &str) -> Result<(String, &str), String> {
    let trimmed = input.trim_start();
    let mut chars = trimmed.char_indices();
    let (_, first) = chars.next().ok_or_else(|| "expected a string".to_string())?;
    if first != '"' {
        return Err("expected a double-quoted string".to_string());
    }
    let mut out = String::new();
    let mut escaped = false;
    for (index, ch) in chars {
        if escaped {
            match ch {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Ok((out, &trimmed[index + 1..]));
        } else {
            out.push(ch);
        }
    }
    Err("unterminated string".to_string())
}

fn parse_string_value(input: &str) -> Result<String, String> {
    let (value, rest) = parse_quoted(input)?;
    if rest.trim().is_empty() {
        Ok(value)
    } else {
        Err(format!("unexpected trailing characters: {}", rest.trim()))
    }
}

fn parse_string_array(input: &str) -> Result<Vec<String>, String> {
    let text = input.trim();
    let rest = text
        .strip_prefix('[')
        .ok_or_else(|| "expected commands = [ ... ]".to_string())?;
    let mut rest = rest;
    let mut values = Vec::new();
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(']') {
            if !after.trim().is_empty() {
                return Err("unexpected trailing characters after commands array".to_string());
            }
            break;
        }
        let (value, after_value) = parse_quoted(rest)?;
        values.push(value);
        rest = after_value.trim_start();
        if let Some(after) = rest.strip_prefix(',') {
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix(']') {
            if !after.trim().is_empty() {
                return Err("unexpected trailing characters after commands array".to_string());
            }
            break;
        }
        return Err("expected ',' or ']' in commands array".to_string());
    }
    Ok(values)
}

fn brackets_balanced(text: &str) -> bool {
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            depth -= 1;
        }
    }
    depth <= 0 && !in_string
}

fn load_pipelines(path: &Path) -> Result<Vec<Pipeline>, String> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let lines: Vec<&str> = text.lines().collect();
    let mut pipelines: Vec<Pipeline> = Vec::new();
    let mut current_pipeline: Option<usize> = None;
    let mut current_step: Option<usize> = None;
    let mut index = 0usize;

    while index < lines.len() {
        let raw = strip_comment(lines[index]).trim().to_string();
        let line_number = index + 1;
        index += 1;
        if raw.is_empty() {
            continue;
        }
        if raw == "[[pipelines]]" {
            pipelines.push(Pipeline {
                name: String::new(),
                steps: Vec::new(),
            });
            current_pipeline = Some(pipelines.len() - 1);
            current_step = None;
            continue;
        }
        if raw == "[[pipelines.steps]]" {
            let pipeline_id = current_pipeline
                .ok_or_else(|| format!("line {line_number}: step before pipeline"))?;
            pipelines[pipeline_id].steps.push(Step {
                name: String::new(),
                commands: Vec::new(),
            });
            current_step = Some(pipelines[pipeline_id].steps.len() - 1);
            continue;
        }
        let (key, value) = raw
            .split_once('=')
            .ok_or_else(|| format!("line {line_number}: expected key = value"))?;
        let key = key.trim();
        let value = value.trim();
        match key {
            "name" => {
                let name = parse_string_value(value)
                    .map_err(|e| format!("line {line_number}: {e}"))?;
                if let (Some(pipeline_id), Some(step_id)) = (current_pipeline, current_step) {
                    pipelines[pipeline_id].steps[step_id].name = name;
                } else if let Some(pipeline_id) = current_pipeline {
                    pipelines[pipeline_id].name = name;
                } else {
                    return Err(format!("line {line_number}: name outside pipeline"));
                }
            }
            "commands" => {
                let pipeline_id = current_pipeline
                    .ok_or_else(|| format!("line {line_number}: commands outside pipeline"))?;
                let step_id = current_step
                    .ok_or_else(|| format!("line {line_number}: commands outside step"))?;
                let mut buffer = value.to_string();
                while !brackets_balanced(&buffer) {
                    if index >= lines.len() {
                        return Err(format!("line {line_number}: unterminated commands array"));
                    }
                    buffer.push(' ');
                    buffer.push_str(strip_comment(lines[index]).trim());
                    index += 1;
                }
                let commands = parse_string_array(&buffer)
                    .map_err(|e| format!("line {line_number}: {e}"))?;
                pipelines[pipeline_id].steps[step_id].commands = commands;
            }
            _ => {
                // Ignore unrelated Pipelight keys; the parsed subset is name/commands.
            }
        }
    }

    if pipelines.is_empty() {
        return Err(format!("{} has no [[pipelines]] sections", path.display()));
    }
    let mut seen_names = std::collections::HashSet::new();
    for (pipeline_index, pipeline) in pipelines.iter().enumerate() {
        if pipeline.name.trim().is_empty() {
            return Err(format!("pipeline #{} has no name", pipeline_index + 1));
        }
        if !seen_names.insert(pipeline.name.clone()) {
            return Err(format!("duplicate pipeline name '{}'", pipeline.name));
        }
        if pipeline.steps.is_empty() {
            return Err(format!("pipeline '{}' has no steps", pipeline.name));
        }
        for (step_index, step) in pipeline.steps.iter().enumerate() {
            if step.name.trim().is_empty() {
                return Err(format!(
                    "pipeline '{}' step #{} has no name",
                    pipeline.name,
                    step_index + 1
                ));
            }
            if step.commands.is_empty() {
                return Err(format!(
                    "pipeline '{}' step '{}' has no commands",
                    pipeline.name, step.name
                ));
            }
        }
    }
    Ok(pipelines)
}

fn pipeline_value(pipeline: &Pipeline) -> Value {
    json!({
        "name": pipeline.name,
        "steps": pipeline
            .steps
            .iter()
            .map(|step| json!({
                "name": step.name,
                "commands": step.commands,
            }))
            .collect::<Vec<_>>(),
    })
}

fn find_pipeline<'a>(pipelines: &'a [Pipeline], name: &str) -> Result<&'a Pipeline, String> {
    pipelines
        .iter()
        .find(|pipeline| pipeline.name == name)
        .ok_or_else(|| {
            let available: Vec<&str> = pipelines.iter().map(|p| p.name.as_str()).collect();
            format!(
                "pipeline '{name}' not found (available: {})",
                available.join(", ")
            )
        })
}

fn truncate_output(bytes: &[u8]) -> String {
    const MAX: usize = 200_000;
    let slice = if bytes.len() > MAX { &bytes[..MAX] } else { bytes };
    let mut text = String::from_utf8_lossy(slice).into_owned();
    if bytes.len() > MAX {
        text.push_str("\n...[truncated]");
    }
    text
}

fn run_pipeline(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    let pipelines = load_pipelines(&cfg.config_path)?;
    let name = nonempty_str(map, "pipeline")
        .or_else(|| nonempty_str(map, "name"))
        .ok_or_else(|| "run needs a pipeline name".to_string())?;
    let pipeline = find_pipeline(&pipelines, name)?;
    let step_filter = nonempty_str(map, "step");
    let dry_run = map.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let keep_going = map
        .get("continue_on_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let workdir = match nonempty_str(map, "cwd") {
        Some(cwd) => resolve_path(&cfg.root, cwd),
        None => cfg.root.clone(),
    };
    let shell = nonempty_str(map, "shell")
        .map(str::to_string)
        .unwrap_or_else(|| cfg.shell.clone());

    let selected_steps: Vec<&Step> = pipeline
        .steps
        .iter()
        .filter(|step| step_filter.map(|filter| step.name == filter).unwrap_or(true))
        .collect();
    if selected_steps.is_empty() {
        let available: Vec<&str> = pipeline.steps.iter().map(|s| s.name.as_str()).collect();
        return Err(format!(
            "step '{}' not found in pipeline '{}' (available: {})",
            step_filter.unwrap_or(""),
            pipeline.name,
            available.join(", ")
        ));
    }

    let mut all_ok = true;
    let mut step_results = Vec::new();
    for step in selected_steps {
        let mut step_ok = true;
        let mut command_results = Vec::new();
        for command in &step.commands {
            if dry_run {
                command_results.push(json!({
                    "command": command,
                    "dry_run": true,
                }));
                continue;
            }
            let started = Instant::now();
            let output = Command::new(&shell)
                .arg("-c")
                .arg(command)
                .current_dir(&workdir)
                .output();
            let duration_ms = started.elapsed().as_millis() as u64;
            match output {
                Ok(output) => {
                    let success = output.status.success();
                    if !success {
                        step_ok = false;
                        all_ok = false;
                    }
                    command_results.push(json!({
                        "command": command,
                        "success": success,
                        "exit_code": output.status.code(),
                        "duration_ms": duration_ms,
                        "stdout": truncate_output(&output.stdout),
                        "stderr": truncate_output(&output.stderr),
                    }));
                    if !success && !keep_going {
                        break;
                    }
                }
                Err(error) => {
                    step_ok = false;
                    all_ok = false;
                    command_results.push(json!({
                        "command": command,
                        "success": false,
                        "error": error.to_string(),
                        "duration_ms": duration_ms,
                    }));
                    break;
                }
            }
        }
        step_results.push(json!({
            "name": step.name,
            "ok": step_ok,
            "commands": command_results,
        }));
        if !step_ok && !keep_going {
            break;
        }
    }

    Ok(json!({
        "ok": all_ok,
        "pipeline": pipeline.name,
        "workdir": workdir.to_string_lossy(),
        "shell": shell,
        "dry_run": dry_run,
        "steps": step_results,
    }))
}

fn run(config: &PluginConfig, operation: &str, input: &str) -> Result<Value, String> {
    let op = operation.trim().to_ascii_lowercase();
    let map = input_object(input)?;
    let call_config = config_with_input(config, &map);
    match op.as_str() {
        "about" | "status" => {
            let pipelines = load_pipelines(&call_config.config_path).unwrap_or_default();
            let names: Vec<&str> = pipelines.iter().map(|p| p.name.as_str()).collect();
            Ok(json!({
                "ok": true,
                "plugin": NAME,
                "version": VERSION,
                "description": DESCRIPTION,
                "engine": "rust (cdylib C ABI)",
                "operations": OPERATIONS,
                "config": {
                    "root": call_config.root.to_string_lossy(),
                    "config_path": call_config.config_path.to_string_lossy(),
                    "shell": call_config.shell,
                    "pipelines": names,
                },
                "integration": {
                    "config": "pipelight.toml",
                    "cli": "pipelight run <pipeline>",
                    "manifest": "deploy/zos-pipelight.manifest.json",
                },
            }))
        }
        "tile" => Ok(json!({
            "ok": true,
            "tile": "pipelight",
            "title": "Pipelight pipeline runner",
            "engine": "rust/zos-ffi",
            "actions": ["pipelines", "show", "validate", "run"],
            "config": call_config.config_path.to_string_lossy(),
        })),
        "config" => Ok(json!({
            "ok": true,
            "config": {
                "root": call_config.root.to_string_lossy(),
                "config_path": call_config.config_path.to_string_lossy(),
                "shell": call_config.shell,
            },
        })),
        "pipelines" | "list" => {
            let pipelines = load_pipelines(&call_config.config_path)?;
            Ok(json!({
                "ok": true,
                "config_path": call_config.config_path.to_string_lossy(),
                "pipelines": pipelines.iter().map(pipeline_value).collect::<Vec<_>>(),
            }))
        }
        "show" => {
            let pipelines = load_pipelines(&call_config.config_path)?;
            let name = nonempty_str(&map, "pipeline")
                .or_else(|| nonempty_str(&map, "name"))
                .ok_or_else(|| "show needs a pipeline name".to_string())?;
            let pipeline = find_pipeline(&pipelines, name)?;
            Ok(json!({
                "ok": true,
                "config_path": call_config.config_path.to_string_lossy(),
                "pipeline": pipeline_value(pipeline),
            }))
        }
        "validate" => {
            let pipelines = load_pipelines(&call_config.config_path)?;
            let names: Vec<&str> = pipelines.iter().map(|p| p.name.as_str()).collect();
            let steps: usize = pipelines.iter().map(|p| p.steps.len()).sum();
            let commands: usize = pipelines
                .iter()
                .flat_map(|p| p.steps.iter())
                .map(|s| s.commands.len())
                .sum();
            Ok(json!({
                "ok": true,
                "config_path": call_config.config_path.to_string_lossy(),
                "pipelines": names,
                "pipeline_count": pipelines.len(),
                "step_count": steps,
                "command_count": commands,
            }))
        }
        "run" => run_pipeline(&call_config, &map),
        other => Err(format!(
            "unknown operation '{other}' (expected one of: {})",
            OPERATIONS.join(", ")
        )),
    }
}

// ------------------------------------------------------------------- FFI

const NAME_C: &[u8] = b"zos-pipelight\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-pipelight \xe2\x80\x94 Pipelight pipeline plugin: parse pipelight.toml and list/show/validate/run pipelines\0";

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

    fn sample_pipeline() -> String {
        r#"
# sample
[[pipelines]]
name = "demo"

[[pipelines.steps]]
name = "hello"
commands = [
  "printf hello",
  "printf ' world'",
]

[[pipelines.steps]]
name = "fail"
commands = ["exit 3"]
"#
        .to_string()
    }

    fn temp_file(contents: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "zos-pipelight-{}-{stamp}.toml",
            std::process::id()
        ));
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn parses_pipelines_and_commands() {
        let path = temp_file(&sample_pipeline());
        let pipelines = load_pipelines(&path).unwrap();
        assert_eq!(pipelines.len(), 1);
        assert_eq!(pipelines[0].name, "demo");
        assert_eq!(pipelines[0].steps.len(), 2);
        assert_eq!(pipelines[0].steps[0].name, "hello");
        assert_eq!(
            pipelines[0].steps[0].commands,
            vec!["printf hello", "printf ' world'"]
        );
        assert_eq!(pipelines[0].steps[1].commands, vec!["exit 3"]);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn dry_run_and_real_run() {
        let path = temp_file(&sample_pipeline());
        let cfg = build_config(&json!({"config_path": path.to_string_lossy(), "root": "/tmp"}).to_string()).unwrap();
        let dry = run(&cfg, "run", &json!({"pipeline":"demo","step":"hello","dry_run":true}).to_string()).unwrap();
        assert_eq!(dry["ok"], true);
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["steps"][0]["commands"].as_array().unwrap().len(), 2);

        let real = run(&cfg, "run", &json!({"pipeline":"demo","step":"hello"}).to_string()).unwrap();
        assert_eq!(real["ok"], true);
        assert_eq!(real["steps"][0]["commands"][0]["stdout"], "hello");
        assert_eq!(real["steps"][0]["commands"][1]["stdout"], " world");

        let failed = run(&cfg, "run", &json!({"pipeline":"demo","step":"fail"}).to_string()).unwrap();
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["steps"][0]["commands"][0]["exit_code"], 3);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn about_reports_pipeline_names() {
        let path = temp_file(&sample_pipeline());
        let cfg = build_config(&json!({"config_path": path.to_string_lossy()}).to_string()).unwrap();
        let about = run(&cfg, "about", "{}").unwrap();
        assert_eq!(about["plugin"], NAME);
        assert_eq!(about["config"]["pipelines"][0], "demo");
        let listed = run(&cfg, "pipelines", "{}").unwrap();
        assert_eq!(listed["pipelines"][0]["name"], "demo");
        let validated = run(&cfg, "validate", "{}").unwrap();
        assert_eq!(validated["step_count"], 2);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn unknown_operation_is_reported() {
        let err = run(&PluginConfig::default(), "nope", "{}").unwrap_err();
        assert!(err.contains("unknown operation"));
    }
}
