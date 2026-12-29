//! ZOS FFI plugin that diagonalizes an old project template against new code.
//!
//! The old tree (a directory or a git revision) is the DNA backbone. New code
//! comes from local directories or git/GitHub sources. Every template file is
//! aligned along a weighted diagonal against candidate source files; the best
//! scoring candidate supplies replacement lines (or the whole file in `file`
//! mode), while unmatched template lines survive. Goals from old and new docs
//! are merged into an enriched goal list.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_void};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde_json::{json, Map, Value};

const NAME: &str = "zos-diagonalize";
const VERSION: &str = "0.1.0";
const DESCRIPTION: &str = "zos-diagonalize — align an old project template against new local/GitHub code, enrich goals, and reconstruct from the best parts";
const OPERATIONS: &[&str] = &[
    "status",
    "about",
    "tile",
    "config",
    "goals",
    "enrich",
    "diagonalize",
    "reconstruct",
    "inspect",
];

const DEFAULT_MIN_SCORE: f64 = 0.22;
const DEFAULT_MAX_FILE_BYTES: usize = 512 * 1024;
const DEFAULT_MAX_FILES: usize = 4000;
const DEFAULT_ALIGNMENT_LINES: usize = 600;
const CACHE_DIR: &str = ".sources";
const TREE_DIR: &str = "tree";
const REPORT_FILE: &str = "report.json";
const GOALS_FILE: &str = "GOALS.enriched.md";

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    "vendor",
    ".sources",
    "__pycache__",
    ".wrangler",
    "publish",
];

const GOAL_VERBS: &[&str] = &[
    "add", "allow", "align", "bootstrap", "build", "copy", "create", "delete", "enable",
    "enrich", "expose", "fetch", "find", "inspect", "integrate", "keep", "launch", "list",
    "manage", "match", "package", "parse", "preserve", "produce", "publish", "reconstruct",
    "remove", "replace", "report", "run", "scan", "select", "serve", "support", "test",
    "treat", "use", "validate", "write",
];

const SKIP_HEADINGS: &[&str] = &[
    "contents", "status", "publishing", "license", "installation", "install", "usage",
    "layout", "verification", "limitations", "tests", "files", "related", "see also",
    "what it does", "use it directly", "pipeline", "binaries and files", "nix files",
];

#[derive(Clone, Debug, Default)]
pub struct SourceSpec {
    url: String,
    reference: Option<String>,
    label: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PluginConfig {
    root: PathBuf,
    template: PathBuf,
    template_rev: Option<String>,
    sources: Vec<SourceSpec>,
    out_dir: PathBuf,
    min_score: f64,
    strategy: String,
    include_new_files: bool,
    max_file_bytes: usize,
    max_files: usize,
    alignment_lines: usize,
    goals: Vec<String>,
}

impl Default for PluginConfig {
    fn default() -> Self {
        let root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            template: root.clone(),
            out_dir: root.join("publish").join("diagonalize"),
            root,
            template_rev: None,
            sources: Vec::new(),
            min_score: DEFAULT_MIN_SCORE,
            strategy: "mosaic".to_string(),
            include_new_files: false,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_files: DEFAULT_MAX_FILES,
            alignment_lines: DEFAULT_ALIGNMENT_LINES,
            goals: Vec::new(),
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

fn redact_url(url: &str) -> String {
    if let Some(pos) = url.find("://") {
        let rest = &url[pos + 3..];
        if let Some(at) = rest.find('@') {
            return format!("{}[redacted]@{}", &url[..pos + 3], &rest[at + 1..]);
        }
    }
    url.to_string()
}

fn parse_source_value(value: &Value) -> Option<SourceSpec> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(SourceSpec {
                    url: trimmed.to_string(),
                    reference: None,
                    label: None,
                })
            }
        }
        Value::Object(map) => {
            let url = nonempty_str(map, "url")
                .or_else(|| nonempty_str(map, "repo"))
                .or_else(|| nonempty_str(map, "source"))
                .or_else(|| nonempty_str(map, "github"))?;
            Some(SourceSpec {
                url: url.to_string(),
                reference: nonempty_str(map, "ref")
                    .or_else(|| nonempty_str(map, "branch"))
                    .or_else(|| nonempty_str(map, "revision"))
                    .map(str::to_string),
                label: nonempty_str(map, "label")
                    .or_else(|| nonempty_str(map, "name"))
                    .map(str::to_string),
            })
        }
        _ => None,
    }
}

fn parse_sources_value(value: &Value) -> Vec<SourceSpec> {
    match value {
        Value::Array(items) => items.iter().filter_map(parse_source_value).collect(),
        other => parse_source_value(other).into_iter().collect(),
    }
}

fn parse_goals_value(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn apply_map(cfg: &mut PluginConfig, map: &Map<String, Value>) {
    if let Some(root) = nonempty_str(map, "root") {
        let old_root = cfg.root.clone();
        cfg.root = resolve_path(&old_root, root);
        if !map.contains_key("template") {
            cfg.template = cfg.root.clone();
        }
        if !map.contains_key("out_dir") {
            cfg.out_dir = cfg.root.join("publish").join("diagonalize");
        }
    }
    if let Some(template) = nonempty_str(map, "template") {
        cfg.template = resolve_path(&cfg.root, template);
    }
    if let Some(rev) = nonempty_str(map, "template_rev").or_else(|| nonempty_str(map, "rev")) {
        cfg.template_rev = Some(rev.to_string());
    }
    if map.contains_key("sources") {
        if let Some(value) = map.get("sources") {
            cfg.sources = parse_sources_value(value);
        }
    } else if let Some(value) = map
        .get("source")
        .or_else(|| map.get("repo"))
        .or_else(|| map.get("github"))
    {
        cfg.sources = parse_sources_value(value);
    }
    if let Some(out_dir) = nonempty_str(map, "out_dir") {
        cfg.out_dir = resolve_path(&cfg.root, out_dir);
    }
    if let Some(min_score) = map.get("min_score").and_then(Value::as_f64) {
        cfg.min_score = min_score.clamp(0.0, 1.0);
    }
    if let Some(strategy) = nonempty_str(map, "strategy") {
        cfg.strategy = strategy.to_ascii_lowercase();
    }
    if let Some(include) = map.get("include_new_files").and_then(Value::as_bool) {
        cfg.include_new_files = include;
    }
    if let Some(bytes) = map.get("max_file_bytes").and_then(Value::as_u64) {
        cfg.max_file_bytes = bytes.clamp(1024, 8 * 1024 * 1024) as usize;
    }
    if let Some(lines) = map.get("alignment_lines").and_then(Value::as_u64) {
        cfg.alignment_lines = lines.clamp(50, 4000) as usize;
    }
    if let Some(goals) = map.get("goals") {
        let mut parsed = parse_goals_value(goals);
        if !parsed.is_empty() {
            cfg.goals.append(&mut parsed);
        }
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
    // Goals are additive per call and should not accumulate across invocations.
    apply_map(&mut cfg, map);
    cfg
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

fn config_value(cfg: &PluginConfig) -> Value {
    let sources: Vec<Value> = cfg
        .sources
        .iter()
        .map(|spec| {
            json!({
                "url": redact_url(&spec.url),
                "ref": spec.reference,
                "label": spec.label,
            })
        })
        .collect();
    json!({
        "root": cfg.root.to_string_lossy(),
        "template": cfg.template.to_string_lossy(),
        "template_rev": cfg.template_rev,
        "sources": sources,
        "out_dir": cfg.out_dir.to_string_lossy(),
        "min_score": cfg.min_score,
        "strategy": cfg.strategy,
        "include_new_files": cfg.include_new_files,
        "max_file_bytes": cfg.max_file_bytes,
        "max_files": cfg.max_files,
        "alignment_lines": cfg.alignment_lines,
        "goals": cfg.goals,
    })
}

// ------------------------------------------------------------------ tokens

fn tokenize(text: &str) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            tokens.insert(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.insert(current);
    }
    tokens
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        intersection / union
    }
}

fn trimmed_line(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn line_weight(a: &str, b: &str) -> f64 {
    let left = trimmed_line(a).trim();
    let right = trimmed_line(b).trim();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let ta = tokenize(left);
    let tb = tokenize(right);
    if ta.len() < 2 || tb.len() < 2 {
        // Braces and other single-token punctuation are structural noise.
        return 0.0;
    }
    if left == right {
        return 1.0;
    }
    let length_ratio = (left.len().min(right.len()) as f64) / (left.len().max(right.len()) as f64);
    jaccard(&ta, &tb) * (0.5 + 0.5 * length_ratio)
}

fn align_lines(old_lines: &[String], new_lines: &[String]) -> Vec<(usize, usize)> {
    let n = old_lines.len();
    let m = new_lines.len();
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let mut weights = vec![vec![0.0f64; m]; n];
    for (i, old) in old_lines.iter().enumerate() {
        for (j, new) in new_lines.iter().enumerate() {
            let w = line_weight(old, new);
            if w >= 0.45 {
                weights[i][j] = w;
            }
        }
    }
    let mut dp = vec![vec![0.0f64; m + 1]; n + 1];
    for i in 1..=n {
        for j in 1..=m {
            let mut best = dp[i - 1][j].max(dp[i][j - 1]);
            let w = weights[i - 1][j - 1];
            if w > 0.0 {
                best = best.max(dp[i - 1][j - 1] + w);
            }
            dp[i][j] = best;
        }
    }
    let mut pairs = Vec::new();
    let mut i = n;
    let mut j = m;
    while i > 0 && j > 0 {
        let w = weights[i - 1][j - 1];
        if w > 0.0 && (dp[i][j] - (dp[i - 1][j - 1] + w)).abs() < 1e-9 {
            pairs.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    pairs.reverse();
    pairs
}

fn split_lines(content: &str) -> Vec<String> {
    content.split_inclusive('\n').map(str::to_string).collect()
}

// --------------------------------------------------------------------- trees

#[derive(Clone, Debug)]
struct SourceFile {
    path: String,
    content: String,
    tokens: BTreeSet<String>,
}

impl SourceFile {
    fn new(path: String, content: String) -> Self {
        let tokens = tokenize(&content);
        Self {
            path,
            content,
            tokens,
        }
    }

    fn nonempty_lines(&self) -> usize {
        self.content
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count()
    }
}

fn skip_dir(name: &str, rel: &str) -> bool {
    if SKIP_DIRS.iter().any(|skip| *skip == name) {
        return true;
    }
    rel == "cloudflare/assets/files"
        || rel == "cloudflare/assets/nix"
        || rel.starts_with("cloudflare/assets/files/")
}

fn skip_file_name(name: &str) -> bool {
    name.ends_with(".pyc")
        || name.ends_with(".bundle")
        || name.ends_with(".crate")
        || name.ends_with(".age")
        || name.ends_with(".iso")
}

fn git_path_skipped(rel: &str) -> bool {
    let mut prefix = String::new();
    for part in rel.split('/') {
        if SKIP_DIRS.iter().any(|skip| *skip == part) {
            return true;
        }
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        if prefix == "cloudflare/assets/files" || prefix == "cloudflare/assets/nix" {
            return true;
        }
    }
    false
}

fn push_source_file(
    files: &mut Vec<SourceFile>,
    path: String,
    bytes: Vec<u8>,
    cfg: &PluginConfig,
) -> Result<(), String> {
    if bytes.len() > cfg.max_file_bytes {
        return Ok(());
    }
    if bytes.contains(&0) {
        return Ok(());
    }
    let content = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => return Ok(()),
    };
    files.push(SourceFile::new(path, content));
    if files.len() > cfg.max_files {
        return Err(format!(
            "tree has more than {} text files; narrow the template/source",
            cfg.max_files
        ));
    }
    Ok(())
}

fn walk_dir(
    abs: &Path,
    rel: &Path,
    files: &mut Vec<SourceFile>,
    cfg: &PluginConfig,
) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(abs)
        .map_err(|e| format!("cannot read {}: {e}", abs.display()))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let child_rel = if rel.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel.join(&name)
        };
        let rel_text = child_rel.to_string_lossy().replace('\\', "/");
        if file_type.is_dir() {
            if skip_dir(&name, &rel_text) {
                continue;
            }
            walk_dir(&entry.path(), &child_rel, files, cfg)?;
        } else if file_type.is_file() {
            if skip_file_name(&name) {
                continue;
            }
            let bytes = match fs::read(entry.path()) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            push_source_file(files, rel_text, bytes, cfg)?;
        }
    }
    Ok(())
}

fn scan_dir(root: &Path, cfg: &PluginConfig) -> Result<Vec<SourceFile>, String> {
    if !root.exists() {
        return Err(format!("path does not exist: {}", root.display()));
    }
    if !root.is_dir() {
        return Err(format!("path is not a directory: {}", root.display()));
    }
    let mut files = Vec::new();
    walk_dir(root, Path::new(""), &mut files, cfg)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn command_error(what: &str, out: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", out.status)
    };
    format!("{what}: {detail}")
}

fn scan_git_rev(repo: &Path, rev: &str, cfg: &PluginConfig) -> Result<Vec<SourceFile>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["ls-tree", "-r", "-z", "--name-only", rev])
        .output()
        .map_err(|e| format!("could not run git ls-tree: {e}"))?;
    if !out.status.success() {
        return Err(command_error(
            &format!("git ls-tree {rev} failed in {}", repo.display()),
            &out,
        ));
    }
    let mut files = Vec::new();
    for raw_path in out.stdout.split(|byte| *byte == 0) {
        if raw_path.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(raw_path).into_owned();
        if git_path_skipped(&rel) {
            continue;
        }
        let leaf = rel.rsplit('/').next().unwrap_or(&rel);
        if skip_file_name(leaf) {
            continue;
        }
        let spec = format!("{rev}:{rel}");
        let show = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["show", &spec])
            .output()
            .map_err(|e| format!("could not run git show {spec}: {e}"))?;
        if !show.status.success() {
            continue;
        }
        push_source_file(&mut files, rel, show.stdout, cfg)?;
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn load_template(cfg: &PluginConfig) -> Result<Vec<SourceFile>, String> {
    match &cfg.template_rev {
        Some(rev) => scan_git_rev(&cfg.template, rev, cfg),
        None => scan_dir(&cfg.template, cfg),
    }
}

// ------------------------------------------------------------------- sources

#[derive(Clone, Debug)]
struct LoadedSource {
    label: String,
    url: String,
    commit: Option<String>,
    files: Vec<SourceFile>,
}

fn fnv1a64(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn sanitize_label(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(['-', '.']).to_string();
    if trimmed.is_empty() {
        "source".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn normalize_git_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("git://")
        || url.starts_with("ssh://")
        || url.starts_with("file://")
        || url.starts_with("git@")
        || (url.ends_with(".git") && !url.contains(' '))
    {
        return Ok(url.to_string());
    }
    let trimmed = url.trim_matches('/');
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty() && !url.contains(' ') {
        return Ok(format!(
            "https://github.com/{}/{}.git",
            parts[0],
            parts[1].trim_end_matches(".git")
        ));
    }
    Err(format!(
        "source path does not exist and is not a GitHub/git URL: {}",
        redact_url(raw)
    ))
}

fn derive_label(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let trimmed = without_query.trim_end_matches('/').trim_end_matches(".git");
    let leaf = trimmed.rsplit(['/', ':']).next().unwrap_or(trimmed);
    sanitize_label(leaf)
}

fn git_head(path: &Path) -> Option<String> {
    Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|commit| !commit.is_empty())
}

fn clone_source(url: &str, reference: Option<&str>, dest: &Path) -> Result<(), String> {
    let run = |with_branch: bool| -> Result<(), String> {
        let mut command = Command::new("git");
        command
            .arg("-c")
            .arg("http.lowSpeedLimit=1000")
            .arg("-c")
            .arg("http.lowSpeedTime=20")
            .args(["clone", "--depth", "1"]);
        if with_branch {
            if let Some(reference) = reference {
                command.args(["--branch", reference]);
            }
        }
        command
            .arg("--")
            .arg(url)
            .arg(dest)
            .env("GIT_TERMINAL_PROMPT", "0");
        let out = command
            .output()
            .map_err(|e| format!("could not run git clone: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(command_error(&format!("git clone failed for {}", redact_url(url)), &out))
        }
    };
    if reference.is_some() {
        if run(true).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_dir_all(dest);
    }
    run(false)?;
    if let Some(reference) = reference {
        let out = Command::new("git")
            .arg("-C")
            .arg(dest)
            .args(["checkout", "--detach", reference])
            .output()
            .map_err(|e| format!("could not run git checkout: {e}"))?;
        if !out.status.success() {
            return Err(command_error(
                &format!("git checkout {reference} failed"),
                &out,
            ));
        }
    }
    Ok(())
}

fn load_sources(cfg: &PluginConfig) -> Result<Vec<LoadedSource>, String> {
    let cache_root = cfg.out_dir.join(CACHE_DIR);
    let mut loaded = Vec::new();
    let mut used_labels: BTreeSet<String> = BTreeSet::new();
    for spec in &cfg.sources {
        let raw = spec.url.trim();
        if raw.is_empty() {
            continue;
        }
        let (raw_url, fragment_ref) = match raw.split_once('#') {
            Some((left, right)) if !left.is_empty() && !right.is_empty() => (left, Some(right)),
            _ => (raw, None),
        };
        let reference = spec
            .reference
            .clone()
            .or_else(|| fragment_ref.map(str::to_string));
        let local = resolve_path(&cfg.root, raw_url);
        let (url, files, commit, default_label) = if local.exists() {
            let files = scan_dir(&local, cfg)?;
            let label = local
                .file_name()
                .map(|name| sanitize_label(&name.to_string_lossy()))
                .unwrap_or_else(|| "source".to_string());
            (
                local.to_string_lossy().into_owned(),
                files,
                git_head(&local),
                label,
            )
        } else {
            let url = normalize_git_url(raw_url)?;
            let label = derive_label(&url);
            let key = format!(
                "{}-{:016x}",
                sanitize_label(&label),
                fnv1a64(&format!("{url}#{}", reference.as_deref().unwrap_or("")))
            );
            let cache = cache_root.join(key);
            let refresh = cache.exists();
            if refresh {
                // Reuse an existing checkout; only clone when it is incomplete.
                let complete = cache.join(".git").exists()
                    && fs::read_dir(&cache)
                        .map(|mut entries| entries.next().is_some())
                        .unwrap_or(false);
                if !complete {
                    let _ = fs::remove_dir_all(&cache);
                }
            }
            if !cache.exists() {
                if let Some(parent) = cache.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
                }
                clone_source(&url, reference.as_deref(), &cache)?;
            }
            let files = scan_dir(&cache, cfg)?;
            (url, files, git_head(&cache), label)
        };
        let mut label = spec
            .label
            .clone()
            .map(|value| sanitize_label(&value))
            .unwrap_or(default_label);
        if used_labels.contains(&label) {
            let mut suffix = 2;
            while used_labels.contains(&format!("{label}-{suffix}")) {
                suffix += 1;
            }
            label = format!("{label}-{suffix}");
        }
        used_labels.insert(label.clone());
        loaded.push(LoadedSource {
            label,
            url: redact_url(&url),
            commit,
            files,
        });
    }
    Ok(loaded)
}

// --------------------------------------------------------------------- goals

fn goal_word(text: &str) -> bool {
    text.split(|ch: char| !ch.is_alphanumeric())
        .any(|word| GOAL_VERBS.contains(&word.to_ascii_lowercase().as_str()))
}

fn bullet_text(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    let digits = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .count();
    if digits > 0 {
        let rest = &trimmed[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some(rest.trim());
        }
    }
    None
}

fn extract_goals_from_files(files: &[SourceFile]) -> Vec<(String, String)> {
    let mut goals = Vec::new();
    for file in files {
        if !file.path.to_ascii_lowercase().ends_with(".md") {
            continue;
        }
        for line in file.content.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix('#') {
                let level = trimmed.chars().take_while(|ch| *ch == '#').count();
                let heading = rest.trim();
                let lower = heading.to_ascii_lowercase();
                if (2..=3).contains(&level)
                    && heading.chars().count() >= 6
                    && !SKIP_HEADINGS.contains(&lower.as_str())
                    && (goal_word(heading) || heading.split_whitespace().count() >= 4)
                {
                    goals.push((heading.to_string(), file.path.clone()));
                }
            } else if let Some(item) = bullet_text(trimmed) {
                if item.chars().count() >= 12 && goal_word(item) {
                    goals.push((item.to_string(), file.path.clone()));
                }
            }
        }
    }
    goals
}

fn normalize_goal_key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', ';'])
        .to_ascii_lowercase()
}

fn enrich_goals(
    old_goals: Vec<(String, String)>,
    new_goals: Vec<(String, String, String)>,
    input_goals: &[String],
) -> Value {
    let mut order: Vec<String> = Vec::new();
    let mut entries: BTreeMap<String, Value> = BTreeMap::new();
    let mut add = |text: &str, source: &str, origin: &str| {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let key = normalize_goal_key(text);
        order.push(key.clone());
        let entry = entries.entry(key).or_insert_with(|| {
            json!({
                "text": text,
                "sources": [],
                "origins": [],
            })
        });
        let sources = entry["sources"].as_array_mut().expect("sources array");
        if !sources.iter().any(|value| value.as_str() == Some(source)) {
            sources.push(json!(source));
        }
        let origins = entry["origins"].as_array_mut().expect("origins array");
        if !origins.iter().any(|value| value.as_str() == Some(origin)) {
            origins.push(json!(origin));
        }
    };
    for (text, origin) in &old_goals {
        add(text, "old", origin);
    }
    for text in input_goals {
        add(text, "input", "goals");
    }
    for (text, source, origin) in &new_goals {
        add(text, source, origin);
    }

    let mut seen = BTreeSet::new();
    let mut enriched = Vec::new();
    for key in order {
        if !seen.insert(key.clone()) {
            continue;
        }
        if let Some(entry) = entries.get(&key) {
            enriched.push(entry.clone());
        }
    }

    let old_tokens: Vec<(String, BTreeSet<String>)> = old_goals
        .iter()
        .map(|(text, _)| (text.clone(), tokenize(text)))
        .collect();
    let mut matches = Vec::new();
    for (new_text, source, _) in &new_goals {
        let new_tokens = tokenize(new_text);
        let mut best: Option<(f64, &str)> = None;
        for (old_text, old_tokens) in &old_tokens {
            let score = jaccard(old_tokens, &new_tokens);
            if score >= 0.4 && best.map(|(b, _)| score > b).unwrap_or(true) {
                best = Some((score, old_text.as_str()));
            }
        }
        if let Some((score, old_text)) = best {
            matches.push(json!({
                "old": old_text,
                "new": new_text,
                "source": source,
                "score": (score * 10000.0).round() / 10000.0,
            }));
        }
    }

    json!({
        "old_goals": old_goals.iter().map(|(text, origin)| json!({"text": text, "origin": origin})).collect::<Vec<_>>(),
        "new_goals": new_goals.iter().map(|(text, source, origin)| json!({"text": text, "source": source, "origin": origin})).collect::<Vec<_>>(),
        "input_goals": input_goals,
        "enriched_goals": enriched,
        "goal_matches": matches,
        "counts": {
            "old": old_goals.len(),
            "new": new_goals.len(),
            "input": input_goals.len(),
            "enriched": entries.len(),
        },
    })
}

fn render_goals_markdown(cfg: &PluginConfig, sources: &[LoadedSource], goals: &Value) -> String {
    let mut out = String::new();
    out.push_str("# Enriched project goals\n\n");
    out.push_str(&format!("Template: `{}`{}\n\n", cfg.template.display(), cfg.template_rev.as_ref().map(|rev| format!(" @ `{rev}`")).unwrap_or_default()));
    if sources.is_empty() {
        out.push_str("Sources: none\n\n");
    } else {
        out.push_str("Sources:\n");
        for source in sources {
            out.push_str(&format!(
                "- `{}` ({}{})\n",
                source.label,
                source.url,
                source.commit.as_ref().map(|commit| format!(" @ `{}`", &commit[..commit.len().min(12)])).unwrap_or_default()
            ));
        }
        out.push('\n');
    }
    out.push_str("## Goals\n\n");
    if let Some(items) = goals["enriched_goals"].as_array() {
        if items.is_empty() {
            out.push_str("_No goals were found in the template, sources, or input._\n");
        }
        for item in items {
            let text = item["text"].as_str().unwrap_or_default();
            let sources: Vec<&str> = item["sources"]
                .as_array()
                .map(|values| values.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            out.push_str(&format!("- [{}] {}\n", sources.join(", "), text));
        }
    }
    out
}

fn collect_goals(
    cfg: &PluginConfig,
    template: &[SourceFile],
    sources: &[LoadedSource],
) -> Value {
    let old_goals = extract_goals_from_files(template);
    let mut new_goals = Vec::new();
    for source in sources {
        for (text, origin) in extract_goals_from_files(&source.files) {
            new_goals.push((text, source.label.clone(), format!("{}:{origin}", source.label)));
        }
    }
    enrich_goals(old_goals, new_goals, &cfg.goals)
}

// ----------------------------------------------------------------- alignment

#[derive(Clone, Debug)]
struct Candidate {
    source: String,
    source_url: String,
    path: String,
    score: f64,
    path_score: f64,
    content_similarity: f64,
    alignment_coverage: f64,
    aligned_pairs: usize,
    old_lines: usize,
    new_lines: usize,
    truncated: bool,
    new_content: String,
    pairs: Vec<(usize, usize)>,
}

#[derive(Clone, Debug)]
struct FilePlan {
    path: String,
    selected: Option<Candidate>,
    candidates: Vec<Candidate>,
    action: String,
    changed_lines: usize,
    inserted_lines: usize,
    kept_old_lines: usize,
    truncated: bool,
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn extension(path: &str) -> &str {
    basename(path).rsplit_once('.').map(|(_, ext)| ext).unwrap_or("")
}

fn path_score(old_path: &str, new_path: &str) -> f64 {
    if old_path == new_path {
        return 0.45;
    }
    let mut score = 0.0;
    if basename(old_path) == basename(new_path) {
        score += 0.22;
    } else {
        let old_tokens = tokenize(old_path);
        let new_tokens = tokenize(new_path);
        score += jaccard(&old_tokens, &new_tokens) * 0.18;
    }
    let old_ext = extension(old_path);
    if !old_ext.is_empty() && old_ext == extension(new_path) {
        score += 0.05;
    }
    score
}

fn alignment_for_file(old: &SourceFile, new: &SourceFile, cfg: &PluginConfig) -> (Vec<(usize, usize)>, bool, usize) {
    let old_all = split_lines(&old.content);
    let new_all = split_lines(&new.content);
    let truncated = old_all.len() > cfg.alignment_lines || new_all.len() > cfg.alignment_lines;
    let old_lines: Vec<String> = old_all.iter().take(cfg.alignment_lines).cloned().collect();
    let new_lines: Vec<String> = new_all.iter().take(cfg.alignment_lines).cloned().collect();
    let pairs = align_lines(&old_lines, &new_lines);
    (pairs, truncated, old_all.len())
}

fn candidate_score(
    old: &SourceFile,
    new: &SourceFile,
    path: f64,
    content: f64,
    coverage: f64,
) -> f64 {
    let quality_bonus = if new.nonempty_lines() > old.nonempty_lines() {
        0.03
    } else {
        0.0
    };
    (path + 0.35 * content + 0.25 * coverage + quality_bonus).clamp(0.0, 1.0)
}

fn build_candidate(
    old: &SourceFile,
    source: &LoadedSource,
    new: &SourceFile,
    cfg: &PluginConfig,
) -> Option<Candidate> {
    let ps = path_score(&old.path, &new.path);
    let content = jaccard(&old.tokens, &new.tokens);
    let (pairs, truncated, old_line_count) = alignment_for_file(old, new, cfg);
    let new_line_count = split_lines(&new.content).len();
    let min_lines = old_line_count.min(new_line_count).max(1);
    let coverage = ((pairs.len() as f64) / (min_lines as f64)).clamp(0.0, 1.0);
    let gate = content >= 0.06
        || pairs.len() >= 2
        || (old.path == new.path && content >= 0.02);
    if !gate {
        return None;
    }
    let score = candidate_score(old, new, ps, content, coverage);
    Some(Candidate {
        source: source.label.clone(),
        source_url: source.url.clone(),
        path: new.path.clone(),
        score,
        path_score: ps,
        content_similarity: content,
        alignment_coverage: coverage,
        aligned_pairs: pairs.len(),
        old_lines: old_line_count,
        new_lines: new_line_count,
        truncated,
        new_content: new.content.clone(),
        pairs,
    })
}

fn pre_score(old: &SourceFile, new: &SourceFile) -> f64 {
    path_score(&old.path, &new.path) * 0.65 + jaccard(&old.tokens, &new.tokens) * 0.55
}

fn is_novel_gap_line(line: &str, old_gap: &[String]) -> bool {
    let trimmed = trimmed_line(line).trim();
    if trimmed.is_empty() {
        return false;
    }
    if old_gap
        .iter()
        .any(|old| trimmed_line(old).trim() == trimmed)
    {
        return false;
    }
    if tokenize(trimmed).len() < 2 {
        return false;
    }
    old_gap.iter().all(|old| line_weight(line, old) < 0.45)
}

fn merge_gap(old_gap: &[String], new_gap: &[String]) -> (Vec<String>, usize) {
    if old_gap.is_empty() {
        return (new_gap.to_vec(), new_gap.len());
    }
    let mut merged = Vec::new();
    let mut inserted = 0usize;
    for line in new_gap {
        if is_novel_gap_line(line, old_gap) {
            merged.push(line.clone());
            inserted += 1;
        }
    }
    merged.extend(old_gap.iter().cloned());
    (merged, inserted)
}

fn reconstruct_mosaic(
    old_content: &str,
    candidate: &Candidate,
    alignment_lines: usize,
) -> (String, usize, usize, usize) {
    let old_all = split_lines(old_content);
    let new_all = split_lines(&candidate.new_content);
    let old_limit = old_all.len().min(alignment_lines);
    let new_limit = new_all.len().min(alignment_lines);
    let old_lines = &old_all[..old_limit];
    let new_lines = &new_all[..new_limit];

    let mut out: Vec<String> = Vec::new();
    let mut changed = 0usize;
    let mut inserted = 0usize;
    let mut kept_old = 0usize;
    let mut prev_old = 0usize;
    let mut prev_new = 0usize;

    for &(old_idx, new_idx) in &candidate.pairs {
        if old_idx < prev_old || new_idx < prev_new {
            continue;
        }
        let old_gap = &old_lines[prev_old..old_idx];
        let new_gap = &new_lines[prev_new..new_idx];
        let (merged, gap_inserted) = merge_gap(old_gap, new_gap);
        inserted += gap_inserted;
        kept_old += old_gap.len();
        out.extend(merged);
        let old_line = &old_lines[old_idx];
        let new_line = &new_lines[new_idx];
        if trimmed_line(old_line) != trimmed_line(new_line) {
            changed += 1;
        }
        out.push(new_line.clone());
        prev_old = old_idx + 1;
        prev_new = new_idx + 1;
    }

    let old_suffix = &old_lines[prev_old..];
    let new_suffix = &new_lines[prev_new..];
    if old_suffix.is_empty() && !new_suffix.is_empty() && !candidate.truncated {
        out.extend(new_suffix.iter().cloned());
        inserted += new_suffix.len();
    } else {
        out.extend(old_suffix.iter().cloned());
        kept_old += old_suffix.len();
    }
    if old_all.len() > old_limit {
        out.extend(old_all[old_limit..].iter().cloned());
        kept_old += old_all.len() - old_limit;
    }
    (out.concat(), changed, inserted, kept_old)
}

fn plan_file(old: &SourceFile, sources: &[LoadedSource], cfg: &PluginConfig) -> FilePlan {
    let mut ranked: Vec<(f64, usize, usize)> = Vec::new();
    for (source_idx, source) in sources.iter().enumerate() {
        for (file_idx, new) in source.files.iter().enumerate() {
            ranked.push((pre_score(old, new), source_idx, file_idx));
        }
    }
    ranked.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| sources[a.1].label.cmp(&sources[b.1].label))
            .then_with(|| sources[a.1].files[a.2].path.cmp(&sources[b.1].files[b.2].path))
    });
    let mut candidates = Vec::new();
    for (_, source_idx, file_idx) in ranked.into_iter().take(5) {
        let source = &sources[source_idx];
        let new = &source.files[file_idx];
        if let Some(candidate) = build_candidate(old, source, new, cfg) {
            candidates.push(candidate);
        }
    }
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.path.cmp(&b.path))
    });
    candidates.truncate(5);

    let selected = candidates
        .iter()
        .find(|candidate| candidate.score >= cfg.min_score)
        .cloned();
    let mut action = "keep".to_string();
    let mut changed_lines = 0usize;
    let mut inserted_lines = 0usize;
    let mut kept_old_lines = split_lines(&old.content).len();
    let mut truncated = false;

    if let Some(candidate) = &selected {
        truncated = candidate.truncated;
        if cfg.strategy == "file" {
            if old.content != candidate.new_content {
                action = "replace_file".to_string();
                changed_lines = split_lines(&old.content)
                    .iter()
                    .zip(split_lines(&candidate.new_content).iter())
                    .filter(|(a, b)| trimmed_line(a) != trimmed_line(b))
                    .count();
                kept_old_lines = 0;
            }
        } else {
            let (reconstructed, changed, inserted, kept) =
                reconstruct_mosaic(&old.content, candidate, cfg.alignment_lines);
            changed_lines = changed;
            inserted_lines = inserted;
            kept_old_lines = kept;
            if reconstructed != old.content {
                action = "mosaic".to_string();
            }
        }
    }

    FilePlan {
        path: old.path.clone(),
        selected,
        candidates,
        action,
        changed_lines,
        inserted_lines,
        kept_old_lines,
        truncated,
    }
}

fn plan_reconstruction(
    cfg: &PluginConfig,
    template: &[SourceFile],
    sources: &[LoadedSource],
) -> Vec<FilePlan> {
    template
        .iter()
        .map(|file| plan_file(file, sources, cfg))
        .collect()
}

fn quality_score(file: &SourceFile) -> f64 {
    let path = file.path.to_ascii_lowercase();
    let test_bonus = if path.contains("test") || path.contains("spec") {
        20.0
    } else {
        0.0
    };
    file.nonempty_lines() as f64 + test_bonus
}

fn select_new_files(
    template_paths: &BTreeSet<String>,
    sources: &[LoadedSource],
) -> Vec<(String, String, String)> {
    let mut chosen: BTreeMap<String, (String, String, f64)> = BTreeMap::new();
    for source in sources {
        for file in &source.files {
            if template_paths.contains(&file.path) {
                continue;
            }
            let score = quality_score(file);
            let replace = chosen
                .get(&file.path)
                .map(|(_, _, current)| score > *current)
                .unwrap_or(true);
            if replace {
                chosen.insert(
                    file.path.clone(),
                    (source.label.clone(), file.content.clone(), score),
                );
            }
        }
    }
    chosen
        .into_iter()
        .map(|(path, (source, content, _))| (path, source, content))
        .collect()
}

fn write_tree_file(tree: &Path, rel: &str, content: &str) -> Result<(), String> {
    let path = Path::new(rel);
    if path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::RootDir))
    {
        return Err(format!("refusing unsafe relative path: {rel}"));
    }
    let dest = tree.join(path);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    fs::write(&dest, content).map_err(|e| format!("could not write {}: {e}", dest.display()))
}

fn round4(value: f64) -> f64 {
    (value * 10000.0).round() / 10000.0
}

fn candidate_json(candidate: &Candidate) -> Value {
    json!({
        "source": candidate.source,
        "source_url": candidate.source_url,
        "path": candidate.path,
        "score": round4(candidate.score),
        "path_score": round4(candidate.path_score),
        "content_similarity": round4(candidate.content_similarity),
        "alignment_coverage": round4(candidate.alignment_coverage),
        "aligned_pairs": candidate.aligned_pairs,
        "old_lines": candidate.old_lines,
        "new_lines": candidate.new_lines,
        "truncated_alignment": candidate.truncated,
    })
}

fn plan_json(plan: &FilePlan, cfg: &PluginConfig) -> Value {
    let selected = plan.selected.as_ref().map(candidate_json);
    json!({
        "path": plan.path,
        "action": plan.action,
        "selected": selected,
        "selected_for_replacement": plan.selected.is_some() && plan.action != "keep",
        "strategy": cfg.strategy,
        "min_score": cfg.min_score,
        "changed_lines": plan.changed_lines,
        "inserted_lines": plan.inserted_lines,
        "kept_old_lines": plan.kept_old_lines,
        "truncated_alignment": plan.truncated,
        "candidates": plan.candidates.iter().map(candidate_json).collect::<Vec<_>>(),
    })
}

fn summary_json(
    cfg: &PluginConfig,
    template: &[SourceFile],
    sources: &[LoadedSource],
    plans: &[FilePlan],
    new_files_available: usize,
    new_files_included: &[(String, String)],
    goals: &Value,
) -> Value {
    let replaced = plans.iter().filter(|plan| plan.action == "replace_file").count();
    let mosaics = plans.iter().filter(|plan| plan.action == "mosaic").count();
    let kept = plans.iter().filter(|plan| plan.action == "keep").count();
    let changed_lines: usize = plans.iter().map(|plan| plan.changed_lines).sum();
    let inserted_lines: usize = plans.iter().map(|plan| plan.inserted_lines).sum();
    json!({
        "template": cfg.template.to_string_lossy(),
        "template_rev": cfg.template_rev,
        "template_files": template.len(),
        "sources": sources.iter().map(|source| json!({
            "label": source.label,
            "url": source.url,
            "commit": source.commit,
            "files": source.files.len(),
        })).collect::<Vec<_>>(),
        "strategy": cfg.strategy,
        "min_score": cfg.min_score,
        "matched_files": replaced + mosaics,
        "mosaic_files": mosaics,
        "replaced_files": replaced,
        "kept_files": kept,
        "changed_lines": changed_lines,
        "inserted_lines": inserted_lines,
        "new_files_available": new_files_available,
        "new_files_included": new_files_included.len(),
        "enriched_goals": goals["counts"]["enriched"],
    })
}

fn now_iso() -> String {
    Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn require_sources(cfg: &PluginConfig) -> Result<Vec<LoadedSource>, String> {
    if cfg.sources.is_empty() {
        return Err("no source given: pass source/sources as a local path or GitHub/git URL".to_string());
    }
    let sources = load_sources(cfg)?;
    if sources.is_empty() || sources.iter().all(|source| source.files.is_empty()) {
        return Err("sources contained no readable text files".to_string());
    }
    Ok(sources)
}

fn reconstruct(
    cfg: &PluginConfig,
    template: &[SourceFile],
    sources: &[LoadedSource],
    goals: &Value,
) -> Result<Value, String> {
    if cfg.strategy != "mosaic" && cfg.strategy != "file" {
        return Err(format!(
            "unknown strategy '{}' (expected mosaic or file)",
            cfg.strategy
        ));
    }
    let plans = plan_reconstruction(cfg, template, sources);
    let template_paths: BTreeSet<String> = template.iter().map(|file| file.path.clone()).collect();
    let new_files = select_new_files(&template_paths, sources);
    let new_files_included: Vec<(String, String)> = if cfg.include_new_files {
        new_files
            .iter()
            .map(|(path, source, _)| (path.clone(), source.clone()))
            .collect()
    } else {
        Vec::new()
    };

    fs::create_dir_all(&cfg.out_dir)
        .map_err(|e| format!("could not create {}: {e}", cfg.out_dir.display()))?;
    let tree = cfg.out_dir.join(TREE_DIR);
    if tree.exists() {
        fs::remove_dir_all(&tree)
            .map_err(|e| format!("could not clear {}: {e}", tree.display()))?;
    }
    fs::create_dir_all(&tree).map_err(|e| format!("could not create {}: {e}", tree.display()))?;

    for (old, plan) in template.iter().zip(plans.iter()) {
        let content = match (&plan.selected, plan.action.as_str()) {
            (Some(candidate), "replace_file") => candidate.new_content.clone(),
            (Some(candidate), "mosaic") => {
                reconstruct_mosaic(&old.content, candidate, cfg.alignment_lines).0
            }
            _ => old.content.clone(),
        };
        write_tree_file(&tree, &old.path, &content)?;
    }
    if cfg.include_new_files {
        for (path, _, content) in &new_files {
            write_tree_file(&tree, path, content)?;
        }
    }

    let goals_markdown = render_goals_markdown(cfg, sources, goals);
    fs::write(cfg.out_dir.join(GOALS_FILE), &goals_markdown)
        .map_err(|e| format!("could not write enriched goals: {e}"))?;

    let summary = summary_json(
        cfg,
        template,
        sources,
        &plans,
        new_files.len(),
        &new_files_included,
        goals,
    );
    let report = json!({
        "ok": true,
        "plugin": NAME,
        "version": VERSION,
        "generated_at": now_iso(),
        "mode": "reconstruct",
        "template": cfg.template.to_string_lossy(),
        "template_rev": cfg.template_rev,
        "out_dir": cfg.out_dir.to_string_lossy(),
        "tree": tree.to_string_lossy(),
        "report_file": cfg.out_dir.join(REPORT_FILE).to_string_lossy(),
        "goals_file": cfg.out_dir.join(GOALS_FILE).to_string_lossy(),
        "strategy": cfg.strategy,
        "min_score": cfg.min_score,
        "goals": goals,
        "summary": summary,
        "matches": plans.iter().map(|plan| plan_json(plan, cfg)).collect::<Vec<_>>(),
        "new_files": new_files.iter().map(|(path, source, _)| json!({
            "path": path,
            "source": source,
            "included": cfg.include_new_files,
        })).collect::<Vec<_>>(),
    });
    let report_text = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("could not encode report: {e}"))?;
    fs::write(cfg.out_dir.join(REPORT_FILE), report_text + "\n")
        .map_err(|e| format!("could not write report: {e}"))?;

    Ok(report)
}

// ------------------------------------------------------------------- enrich

const ENRICH_MODES: &[&str] = &["associated", "affine", "similar", "vector"];
const DEFAULT_VECTOR_DIM: usize = 64;

#[derive(Clone, Debug)]
struct EnrichObject {
    id: String,
    path: String,
    source: String,
    kind: String,
    tokens: BTreeSet<String>,
    content: String,
}

#[derive(Clone, Debug)]
struct PgMatch {
    id: Option<String>,
    path: Option<String>,
    source: Option<String>,
    score: f64,
}

fn enrich_kind(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".rs") {
        "rust"
    } else if lower.ends_with(".py") {
        "python"
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".ts") {
        "javascript"
    } else if lower.ends_with(".md") {
        "markdown"
    } else if lower.ends_with(".json") {
        "json"
    } else if lower.ends_with(".toml") {
        "toml"
    } else if lower.ends_with(".yml") || lower.ends_with(".yaml") {
        "yaml"
    } else if lower.ends_with(".sh") {
        "shell"
    } else {
        "object"
    }
}

fn enrich_objects(template: &[SourceFile], sources: &[LoadedSource]) -> Vec<EnrichObject> {
    let mut objects = Vec::new();
    for file in template {
        objects.push(EnrichObject {
            id: format!("template:{}", file.path),
            path: file.path.clone(),
            source: "template".to_string(),
            kind: enrich_kind(&file.path).to_string(),
            tokens: file.tokens.clone(),
            content: file.content.clone(),
        });
    }
    for source in sources {
        for file in &source.files {
            objects.push(EnrichObject {
                id: format!("{}:{}", source.label, file.path),
                path: file.path.clone(),
                source: source.label.clone(),
                kind: enrich_kind(&file.path).to_string(),
                tokens: file.tokens.clone(),
                content: file.content.clone(),
            });
        }
    }
    objects
}

fn hash_embedding(text: &str, dim: usize) -> Vec<f64> {
    let mut vector = vec![0.0f64; dim];
    for token in tokenize(text) {
        let h1 = fnv1a64(&token);
        let idx1 = (h1 % dim as u64) as usize;
        let sign1 = if h1 & 1 == 0 { 1.0 } else { -1.0 };
        vector[idx1] += sign1;
        let h2 = fnv1a64(&format!("{token}#2"));
        let idx2 = ((h2 >> 16) % dim as u64) as usize;
        let sign2 = if h2 & 1 == 0 { 1.0 } else { -1.0 };
        vector[idx2] += sign2;
    }
    let norm = vector.iter().map(|value| value * value).sum::<f64>().sqrt();
    if norm > 0.0 {
        for value in &mut vector {
            *value /= norm;
        }
    }
    vector
}

fn cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na = a.iter().map(|value| value * value).sum::<f64>().sqrt();
    let nb = b.iter().map(|value| value * value).sum::<f64>().sqrt();
    if na <= 0.0 || nb <= 0.0 {
        0.0
    } else {
        (dot / (na * nb)).clamp(0.0, 1.0)
    }
}

fn centered_cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mean_a = a.iter().sum::<f64>() / a.len() as f64;
    let mean_b = b.iter().sum::<f64>() / b.len() as f64;
    let mut dot = 0.0;
    let mut na = 0.0;
    let mut nb = 0.0;
    for (x, y) in a.iter().zip(b) {
        let cx = x - mean_a;
        let cy = y - mean_b;
        dot += cx * cy;
        na += cx * cx;
        nb += cy * cy;
    }
    if na <= 0.0 || nb <= 0.0 {
        0.0
    } else {
        (dot / (na.sqrt() * nb.sqrt())).clamp(0.0, 1.0)
    }
}

fn parse_pg_matches(map: &Map<String, Value>) -> Vec<PgMatch> {
    let raw = map
        .get("pgvector_matches")
        .or_else(|| map.get("vector_matches"))
        .or_else(|| {
            map.get("pgvector").and_then(|value| {
                if value.is_array() {
                    Some(value)
                } else {
                    value.get("results").or_else(|| value.get("matches"))
                }
            })
        });
    raw.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let obj = item.as_object()?;
                    let score = obj
                        .get("score")
                        .or_else(|| obj.get("similarity"))
                        .and_then(Value::as_f64)?;
                    Some(PgMatch {
                        id: nonempty_str(obj, "id").map(str::to_string),
                        path: nonempty_str(obj, "path").map(str::to_string),
                        source: nonempty_str(obj, "source").map(str::to_string),
                        score: score.clamp(-1.0, 1.0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn pg_match_for<'a>(matches: &'a [PgMatch], cand: &EnrichObject) -> Option<&'a PgMatch> {
    matches
        .iter()
        .filter(|m| {
            let id_matches = m
                .id
                .as_deref()
                .map(|value| value == cand.id || value == cand.path)
                .unwrap_or(false);
            let path_matches = m
                .path
                .as_deref()
                .map(|value| value == cand.path)
                .unwrap_or(false);
            let source_ok = m
                .source
                .as_deref()
                .map(|value| value == cand.source)
                .unwrap_or(true);
            id_matches || (path_matches && source_ok)
        })
        .max_by(|a, b| a.score.partial_cmp(&b.score).unwrap_or(std::cmp::Ordering::Equal))
}

fn postgres_plan_info(map: &Map<String, Value>) -> Option<Value> {
    let plan = map
        .get("postgres_plan")
        .or_else(|| map.get("pgvector").and_then(|value| value.get("plan")))?;
    if !plan.is_object() {
        return Some(json!({"provided": true, "valid": false}));
    }
    let total_cost = plan.get("total_cost").and_then(Value::as_f64);
    let plan_rows = plan.get("plan_rows").and_then(Value::as_f64);
    let node_type = plan.get("node_type").and_then(Value::as_str);
    match (total_cost, plan_rows) {
        (Some(total), Some(rows)) => {
            let unit_cost = total / rows.max(1.0);
            Some(json!({
                "provided": true,
                "valid": true,
                "total_cost": total,
                "plan_rows": rows,
                "node_type": node_type,
                "unit_cost": round4(unit_cost),
            }))
        }
        _ => Some(json!({"provided": true, "valid": false})),
    }
}

fn round_map(map: &BTreeMap<String, f64>) -> Value {
    let mut obj = Map::new();
    for (key, value) in map {
        obj.insert(key.clone(), json!(round4(*value)));
    }
    Value::Object(obj)
}

fn enrich_cost_plan(
    modes: &[String],
    weights: &BTreeMap<String, f64>,
    object_count: usize,
    limit: usize,
    postgres: Option<&Value>,
) -> (Value, BTreeMap<String, f64>) {
    let mut pg_factor = 1.0;
    let mut vector_unit = 1.4;
    if let Some(info) = postgres {
        if info.get("valid").and_then(Value::as_bool) == Some(true) {
            let unit = info
                .get("unit_cost")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            vector_unit = unit.clamp(0.5, 4.0);
            pg_factor = (10.0 / (10.0 + unit)).clamp(0.5, 1.0);
        }
    }

    let mut raw = BTreeMap::new();
    for mode in modes {
        let base = weights.get(mode).copied().unwrap_or(0.0);
        let factor = if mode == "vector" { pg_factor } else { 1.0 };
        raw.insert(mode.clone(), base * factor);
    }
    let sum: f64 = raw.values().sum();
    let mut effective = BTreeMap::new();
    if sum > 0.0 {
        for (mode, weight) in &raw {
            effective.insert(mode.clone(), weight / sum);
        }
    } else {
        let equal = 1.0 / modes.len().max(1) as f64;
        for mode in modes {
            effective.insert(mode.clone(), equal);
        }
    }

    let mut ops: Vec<(f64, Value)> = Vec::new();
    let mut total_cost = 0.0;
    for mode in modes {
        let unit = match mode.as_str() {
            "associated" => 1.0,
            "similar" => 1.1,
            "vector" => vector_unit,
            "affine" => 1.5,
            _ => 1.0,
        };
        let cost = object_count as f64 * unit;
        let rows = ((object_count as f64) * effective.get(mode).copied().unwrap_or(0.0))
            .ceil()
            .max(1.0);
        total_cost += cost;
        ops.push((
            cost / rows,
            json!({
                "op": "scan",
                "mode": mode,
                "graph_pattern": format!("?query zos:{mode} ?object"),
                "estimated_rows": rows,
                "unit_cost": round4(unit),
                "cost": round4(cost),
                "cost_per_row": round4(cost / rows),
            }),
        ));
    }
    ops.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut algebra = Vec::new();
    for (idx, (_, mut op)) in ops.into_iter().enumerate() {
        op["order"] = json!(idx + 1);
        algebra.push(op);
    }
    let join_order = algebra.len() + 1;
    algebra.push(json!({
        "op": "join",
        "on": "?object",
        "order": join_order,
        "note": "join object scans on id/path, dropping query self",
    }));
    algebra.push(json!({
        "op": "orderBy",
        "expr": "sum(effective_weight * mode_score)",
        "order": join_order + 1,
        "limit": limit,
    }));
    let patterns: Vec<String> = modes
        .iter()
        .map(|mode| format!("?query zos:{mode} ?object ."))
        .collect();
    let sparql = format!(
        "PREFIX zos: <https://zos.local/ns#>\nSELECT ?object ?path ?score WHERE {{ {} ?object zos:path ?path . }} ORDER BY DESC(?score) LIMIT {}",
        patterns.join(" "),
        limit
    );
    let plan = json!({
        "engine": "sparql-cost",
        "sparql": sparql,
        "modes": modes,
        "base_weights": round_map(weights),
        "effective_weights": round_map(&effective),
        "estimated_cost": round4(total_cost),
        "algebra": algebra,
        "postgres": postgres.cloned().unwrap_or_else(|| json!({"provided": false})),
    });
    (plan, effective)
}

fn enrich_associated_score(
    seed: Option<&EnrichObject>,
    query_text: &str,
    query_tokens: &BTreeSet<String>,
    cand: &EnrichObject,
) -> (f64, Vec<String>) {
    let mut score = 0.0;
    let mut evidence: Vec<String> = Vec::new();
    if let Some(seed) = seed {
        if seed.path == cand.path {
            score += 0.35;
            evidence.push("same_path".to_string());
        }
        if basename(&seed.path) == basename(&cand.path) {
            score += 0.2;
            evidence.push("same_basename".to_string());
        }
        let seed_dir = seed.path.rsplit_once('/').map(|(dir, _)| dir);
        let cand_dir = cand.path.rsplit_once('/').map(|(dir, _)| dir);
        if seed_dir.is_some() && seed_dir == cand_dir {
            score += 0.2;
            evidence.push("same_directory".to_string());
        }
        let path_tokens = jaccard(&tokenize(&seed.path), &tokenize(&cand.path));
        if path_tokens > 0.0 {
            score += path_tokens * 0.25;
            if path_tokens > 0.1 {
                evidence.push("path_tokens".to_string());
            }
        }
        let stem = basename(&cand.path).split('.').next().unwrap_or("");
        if stem.len() >= 3 && seed.content.contains(stem) {
            score += 0.25;
            evidence.push("referenced_in_seed".to_string());
        }
        let content_overlap = jaccard(&seed.tokens, &cand.tokens);
        if content_overlap > 0.05 {
            score += content_overlap * 0.2;
            evidence.push("content_overlap".to_string());
        }
    } else {
        let token_overlap = jaccard(query_tokens, &cand.tokens);
        if token_overlap > 0.0 {
            score += token_overlap * 0.6;
            evidence.push("token_overlap".to_string());
        }
        let path_overlap = jaccard(query_tokens, &tokenize(&cand.path));
        if path_overlap > 0.0 {
            score += path_overlap * 0.4;
            evidence.push("path_tokens".to_string());
        }
        if !cand.path.is_empty()
            && query_text
                .to_ascii_lowercase()
                .contains(&cand.path.to_ascii_lowercase())
        {
            score += 0.2;
            evidence.push("query_mentions_path".to_string());
        }
    }
    (score.clamp(0.0, 1.0), evidence)
}

fn enrich_similar_score(
    seed_path: Option<&str>,
    query_tokens: &BTreeSet<String>,
    cand: &EnrichObject,
) -> f64 {
    let lexical = jaccard(query_tokens, &cand.tokens);
    let path_part = match seed_path {
        Some(path) => path_score(path, &cand.path),
        None => jaccard(query_tokens, &tokenize(&cand.path)),
    };
    (0.8 * lexical + 0.2 * path_part).clamp(0.0, 1.0)
}

fn enrich_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    let template = load_template(cfg)?;
    let sources = load_sources(cfg)?;
    let objects = enrich_objects(&template, &sources);
    if objects.is_empty() {
        return Err("enrich found no readable objects in template/sources".to_string());
    }

    let query_object_key = nonempty_str(map, "object")
        .or_else(|| nonempty_str(map, "id"))
        .or_else(|| nonempty_str(map, "path"));
    let seed_index = if let Some(key) = query_object_key {
        let found = objects.iter().position(|obj| {
            obj.id == key || obj.path == key || format!("{}:{}", obj.source, obj.path) == key
        });
        if found.is_none() {
            return Err(format!("query object '{key}' not found in template/sources"));
        }
        found
    } else {
        None
    };
    let seed = seed_index.map(|idx| &objects[idx]);
    let query_text = if let Some(text) = nonempty_str(map, "query")
        .or_else(|| nonempty_str(map, "text"))
        .or_else(|| nonempty_str(map, "content"))
    {
        text.to_string()
    } else if let Some(seed) = seed {
        seed.content.clone()
    } else {
        return Err("enrich requires query/text/content or an object/path seed".to_string());
    };
    if query_text.trim().is_empty() {
        return Err("enrich query text is empty".to_string());
    }
    let query_tokens = tokenize(&query_text);
    let vector_dim = map
        .get("vector_dim")
        .or_else(|| map.get("embedding_dim"))
        .and_then(Value::as_u64)
        .map(|value| value.clamp(8, 512) as usize)
        .unwrap_or(DEFAULT_VECTOR_DIM);
    let query_embedding = hash_embedding(&query_text, vector_dim);
    let limit = map
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 100) as usize)
        .unwrap_or(10);
    let min_score = map
        .get("min_score")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);

    let modes: Vec<String> = match map.get("modes") {
        Some(Value::Array(items)) => {
            let mut selected = Vec::new();
            for item in items {
                let mode = item.as_str().unwrap_or("").trim().to_ascii_lowercase();
                if !ENRICH_MODES.contains(&mode.as_str()) {
                    return Err(format!(
                        "unknown enrich mode '{mode}' (expected one of: {})",
                        ENRICH_MODES.join(", ")
                    ));
                }
                if !selected.contains(&mode) {
                    selected.push(mode);
                }
            }
            if selected.is_empty() {
                return Err("modes must contain at least one mode".to_string());
            }
            selected
        }
        _ => ENRICH_MODES.iter().map(|mode| mode.to_string()).collect(),
    };

    let mut weights: BTreeMap<String, f64> = BTreeMap::new();
    weights.insert("associated".to_string(), 0.30);
    weights.insert("affine".to_string(), 0.20);
    weights.insert("similar".to_string(), 0.25);
    weights.insert("vector".to_string(), 0.25);
    if let Some(Value::Object(provided)) = map.get("weights") {
        for (mode, value) in provided {
            if let Some(number) = value.as_f64() {
                weights.insert(mode.clone(), number.clamp(0.0, 10.0));
            }
        }
    }
    let requested_sum: f64 = modes
        .iter()
        .map(|mode| weights.get(mode).copied().unwrap_or(0.0))
        .sum();
    if requested_sum > 0.0 {
        for mode in &modes {
            if let Some(weight) = weights.get_mut(mode) {
                *weight /= requested_sum;
            }
        }
    }
    let pg_matches = parse_pg_matches(map);
    let pgvector_only = map
        .get("use_pgvector_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let postgres = postgres_plan_info(map);
    let (planner, effective_weights) =
        enrich_cost_plan(&modes, &weights, objects.len(), limit, postgres.as_ref());

    let mut ranked: Vec<Value> = Vec::new();
    for (idx, cand) in objects.iter().enumerate() {
        if seed_index == Some(idx) {
            continue;
        }
        let mut scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut evidence = Vec::new();
        for mode in &modes {
            let score = match mode.as_str() {
                "associated" => {
                    let (value, ev) = enrich_associated_score(seed, &query_text, &query_tokens, cand);
                    evidence.extend(ev);
                    value
                }
                "similar" => enrich_similar_score(seed.map(|obj| obj.path.as_str()), &query_tokens, cand),
                "affine" => centered_cosine_similarity(&query_embedding, &hash_embedding(&cand.content, vector_dim)),
                "vector" => {
                    if let Some(matched) = pg_match_for(&pg_matches, cand) {
                        evidence.push(format!("pgvector:{}", matched.id.as_deref().or(matched.path.as_deref()).unwrap_or("match")));
                        matched.score.clamp(0.0, 1.0)
                    } else if pgvector_only {
                        0.0
                    } else {
                        cosine_similarity(&query_embedding, &hash_embedding(&cand.content, vector_dim))
                    }
                }
                _ => 0.0,
            };
            scores.insert(mode.clone(), score);
        }
        let mut weighted = BTreeMap::new();
        let mut total = 0.0;
        for mode in &modes {
            let weight = effective_weights.get(mode).copied().unwrap_or(0.0);
            let score = scores.get(mode).copied().unwrap_or(0.0);
            weighted.insert(mode.clone(), weight * score);
            total += weight * score;
        }
        if total < min_score {
            continue;
        }
        let pg_match = pg_match_for(&pg_matches, cand);
        let vector_source = if pg_match.is_some() {
            "pgvector"
        } else if pgvector_only {
            "none"
        } else {
            "local"
        };
        evidence.sort();
        evidence.dedup();
        ranked.push(json!({
            "id": cand.id,
            "path": cand.path,
            "source": cand.source,
            "kind": cand.kind,
            "bytes": cand.content.len(),
            "tokens": cand.tokens.len(),
            "score": round4(total),
            "scores": round_map(&scores),
            "weighted_scores": round_map(&weighted),
            "vector_source": vector_source,
            "pgvector_score": pg_match.map(|m| m.score),
            "evidence": evidence,
        }));
    }
    ranked.sort_by(|a, b| {
        let sa = a["score"].as_f64().unwrap_or(0.0);
        let sb = b["score"].as_f64().unwrap_or(0.0);
        sb.partial_cmp(&sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a["id"].as_str().unwrap_or("").cmp(b["id"].as_str().unwrap_or("")))
    });
    ranked.truncate(limit);
    for (idx, item) in ranked.iter_mut().enumerate() {
        item["rank"] = json!(idx + 1);
    }

    Ok(json!({
        "ok": true,
        "plugin": NAME,
        "mode": "enrich",
        "query": {
            "text": query_text,
            "seed" : seed.map(|obj| json!({"id": obj.id, "path": obj.path, "source": obj.source})),
            "tokens": query_tokens.len(),
            "vector_dim": vector_dim,
        },
        "object_count": objects.len(),
        "result_count": ranked.len(),
        "limit": limit,
        "min_score": min_score,
        "modes": modes,
        "weights": round_map(&weights),
        "planner": planner,
        "pgvector_matches_supplied": pg_matches.len(),
        "pgvector_only": pgvector_only,
        "vector_sources": {
            "template": template.len(),
            "external_sources": sources.len(),
        },
        "results": ranked,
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
            "strategy": call_config.strategy,
            "config": config_value(&call_config),
            "integration": {
                "pipelight": "pipelight run repo-manager",
                "manifest": "deploy/zos-diagonalize.manifest.json",
                "documentation": "docs/ZOS_DIAGONALIZE.md",
            },
        })),
        "tile" => Ok(json!({
            "ok": true,
            "tile": "diagonalize",
            "title": "ZOS diagonalize — reconstruct old template from best new code",
            "engine": "rust/zos-ffi",
            "actions": ["goals", "enrich", "diagonalize", "reconstruct", "inspect"],
            "defaults": {
                "strategy": "mosaic",
                "min_score": DEFAULT_MIN_SCORE,
                "alignment_lines": DEFAULT_ALIGNMENT_LINES,
            },
        })),
        "config" => Ok(json!({
            "ok": true,
            "config": config_value(&call_config),
        })),
        "goals" => {
            let template = load_template(&call_config)?;
            let sources = load_sources(&call_config)?;
            let goals = collect_goals(&call_config, &template, &sources);
            let mut value = goals;
            value["ok"] = json!(true);
            value["template"] = json!(call_config.template.to_string_lossy());
            value["template_rev"] = json!(call_config.template_rev);
            Ok(value)
        }
        "enrich" => enrich_operation(&call_config, &map),
        "diagonalize" => {
            let template = load_template(&call_config)?;
            let sources = require_sources(&call_config)?;
            if call_config.strategy != "mosaic" && call_config.strategy != "file" {
                return Err(format!(
                    "unknown strategy '{}' (expected mosaic or file)",
                    call_config.strategy
                ));
            }
            let goals = collect_goals(&call_config, &template, &sources);
            let plans = plan_reconstruction(&call_config, &template, &sources);
            let template_paths: BTreeSet<String> =
                template.iter().map(|file| file.path.clone()).collect();
            let new_files = select_new_files(&template_paths, &sources);
            let summary = summary_json(
                &call_config,
                &template,
                &sources,
                &plans,
                new_files.len(),
                &[],
                &goals,
            );
            Ok(json!({
                "ok": true,
                "plugin": NAME,
                "mode": "plan",
                "template": call_config.template.to_string_lossy(),
                "template_rev": call_config.template_rev,
                "out_dir": call_config.out_dir.to_string_lossy(),
                "strategy": call_config.strategy,
                "min_score": call_config.min_score,
                "goals": goals,
                "summary": summary,
                "matches": plans.iter().map(|plan| plan_json(plan, &call_config)).collect::<Vec<_>>(),
                "new_files_available": new_files.iter().map(|(path, source, _)| json!({
                    "path": path,
                    "source": source,
                })).collect::<Vec<_>>(),
            }))
        }
        "reconstruct" => {
            let template = load_template(&call_config)?;
            let sources = require_sources(&call_config)?;
            let goals = collect_goals(&call_config, &template, &sources);
            reconstruct(&call_config, &template, &sources, &goals)
        }
        "inspect" => {
            let report_path = call_config.out_dir.join(REPORT_FILE);
            let text = fs::read_to_string(&report_path)
                .map_err(|e| format!("could not read {}: {e}", report_path.display()))?;
            let report: Value = serde_json::from_str(&text)
                .map_err(|e| format!("report {} is not JSON: {e}", report_path.display()))?;
            Ok(json!({
                "ok": true,
                "report_file": report_path.to_string_lossy(),
                "report": report,
            }))
        }
        other => Err(format!(
            "unknown operation '{other}' (expected one of: {})",
            OPERATIONS.join(", ")
        )),
    }
}

// ----------------------------------------------------------------------- FFI

const NAME_C: &[u8] = b"zos-diagonalize\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-diagonalize \xe2\x80\x94 align an old project template against new local/GitHub code, enrich goals, and reconstruct from the best parts\0";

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

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "zos-diagonalize-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(base: &Path, rel: &str, content: &str) {
        let path = base.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn about_and_config_report_defaults() {
        let root = temp_dir("about");
        let cfg = build_config(&format!(r#"{{"root":"{}"}}"#, root.display()))
            .unwrap();
        assert_eq!(cfg.template, root);
        assert_eq!(cfg.out_dir, root.join("publish/diagonalize"));
        assert_eq!(cfg.strategy, "mosaic");
        let about = run(&cfg, "about", "{}").unwrap();
        assert_eq!(about["plugin"], NAME);
        for operation in ["goals", "diagonalize", "reconstruct", "inspect"] {
            assert!(about["operations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == operation));
        }
        let redacted = config_value(&PluginConfig {
            sources: vec![SourceSpec {
                url: "https://user:secret@example.com/repo.git".to_string(),
                reference: None,
                label: None,
            }],
            ..cfg
        });
        assert!(!redacted.to_string().contains("secret"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn goals_are_enriched_from_old_and_new_docs() {
        let root = temp_dir("goals");
        let template = root.join("old");
        let source = root.join("new");
        write(&template, "README.md", "# Old project\n\n## Goals\n\n- Preserve the old berth allocator\n- Reconstruct the old template from the best code\n");
        write(&source, "README.md", "# New project\n\n## Goals\n\n- Reconstruct the old template from the best code\n- Integrate new GitHub relay code\n");
        write(&template, "src/lib.rs", "pub fn old_only() {}\n");
        write(&source, "src/lib.rs", "pub fn old_only() {}\n");
        let out_dir = root.join("out");
        let cfg = build_config(
            &json!({
                "root": root,
                "template": template,
                "source": source,
                "out_dir": out_dir,
                "goals": ["Keep tokens out of responses"],
            })
            .to_string(),
        )
        .unwrap();
        let goals = run(&cfg, "goals", "{}").unwrap();
        let texts: Vec<&str> = goals["enriched_goals"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["text"].as_str())
            .collect();
        assert!(texts.iter().any(|text| text.contains("Preserve the old berth allocator")));
        assert!(texts.iter().any(|text| text.contains("Integrate new GitHub relay code")));
        assert!(texts.iter().any(|text| text.contains("Keep tokens out")));
        let reconstructed_count = texts
            .iter()
            .filter(|text| text.contains("Reconstruct the old template"))
            .count();
        assert_eq!(reconstructed_count, 1, "duplicate goals should merge");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconstruct_mosaic_replaces_aligned_lines_and_keeps_template_backbone() {
        let root = temp_dir("mosaic");
        let template = root.join("old");
        let weak_source = root.join("weak");
        let best_source = root.join("best");
        write(
            &template,
            "src/lib.rs",
            "pub fn value() -> i32 {\n    let value = 1;\n    value\n}\n\npub fn template_only() -> &'static str {\n    \"keep this template part\"\n}\n",
        );
        write(&template, "README.md", "## Goals\n\n- Preserve legacy template behaviour\n");
        write(&weak_source, "src/lib.rs", "pub fn unrelated() -> bool {\n    false\n}\n");
        write(
            &best_source,
            "src/lib.rs",
            "pub fn value() -> i32 {\n    let value = 2;\n    let bonus = 3;\n    value\n}\n\npub fn template_only() -> &'static str {\n    \"keep this template part\"\n}\n",
        );
        write(&best_source, "README.md", "## Goals\n\n- Integrate best GitHub code\n");
        let out_dir = root.join("out");
        let cfg = build_config(
            &json!({
                "root": root,
                "template": template,
                "sources": [weak_source, {"url": best_source, "label": "best"}],
                "out_dir": out_dir,
            })
            .to_string(),
        )
        .unwrap();
        let result = run(&cfg, "reconstruct", "{}").unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["summary"]["mosaic_files"], 1);
        assert_eq!(result["summary"]["kept_files"], 1);
        let matches = result["matches"].as_array().unwrap();
        let lib_match = matches
            .iter()
            .find(|entry| entry["path"] == "src/lib.rs")
            .unwrap();
        assert_eq!(lib_match["action"], "mosaic");
        assert_eq!(lib_match["selected"]["source"], "best");
        let tree_file = fs::read_to_string(out_dir.join("tree/src/lib.rs")).unwrap();
        assert!(tree_file.contains("let value = 2;"), "{tree_file}");
        assert!(tree_file.contains("let bonus = 3;"), "{tree_file}");
        assert!(tree_file.contains("keep this template part"), "{tree_file}");
        assert!(!tree_file.contains("let value = 1;"), "{tree_file}");
        let goals_md = fs::read_to_string(out_dir.join(GOALS_FILE)).unwrap();
        assert!(goals_md.contains("Preserve legacy template behaviour"));
        assert!(goals_md.contains("Integrate best GitHub code"));
        let inspected = run(&cfg, "inspect", "{}").unwrap();
        assert_eq!(inspected["report"]["summary"]["mosaic_files"], 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn git_template_revision_and_file_strategy_and_git_source() {
        let root = temp_dir("gitrev");
        let repo = root.join("template-repo");
        fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?}: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.invalid"]);
        git(&["config", "user.name", "Test"]);
        write(&repo, "src/lib.rs", "pub fn version() -> u32 {\n    1\n}\n");
        write(&repo, "README.md", "## Goals\n\n- Keep old revision goal\n");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "old version"]);
        let old_commit = git(&["rev-parse", "HEAD"]);
        write(&repo, "src/lib.rs", "pub fn version() -> u32 {\n    99\n}\n");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "new version"]);

        let source = root.join("github-clone");
        fs::create_dir_all(&source).unwrap();
        let git_source = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&source)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        git_source(&["init", "-q"]);
        git_source(&["config", "user.email", "test@example.invalid"]);
        git_source(&["config", "user.name", "Test"]);
        write(&source, "src/lib.rs", "pub fn version() -> u32 {\n    42\n}\n");
        write(&source, "README.md", "## Goals\n\n- Add new GitHub goal\n");
        git_source(&["add", "."]);
        git_source(&["commit", "-q", "-m", "github source"]);
        let file_url = format!("file://{}", source.display());
        let out_dir = root.join("out");
        let cfg = build_config(
            &json!({
                "root": root,
                "template": repo,
                "template_rev": old_commit,
                "sources": [{"url": file_url, "label": "github"}],
                "out_dir": out_dir,
                "strategy": "file",
                "include_new_files": true,
            })
            .to_string(),
        )
        .unwrap();
        let result = run(&cfg, "reconstruct", "{}").unwrap();
        assert_eq!(result["summary"]["replaced_files"], 2);
        let tree_file = fs::read_to_string(out_dir.join("tree/src/lib.rs")).unwrap();
        assert!(tree_file.contains("42"), "{tree_file}");
        assert!(!tree_file.contains("99"), "{tree_file}");
        let tree_readme = fs::read_to_string(out_dir.join("tree/README.md")).unwrap();
        assert!(tree_readme.contains("Add new GitHub goal"), "{tree_readme}");
        let goals_md = fs::read_to_string(out_dir.join(GOALS_FILE)).unwrap();
        assert!(goals_md.contains("Keep old revision goal"));
        assert!(goals_md.contains("Add new GitHub goal"));
        assert!(out_dir.join(".sources").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn plan_and_errors_are_reported() {
        let cfg = PluginConfig::default();
        let err = run(&cfg, "diagonalize", "{}").unwrap_err();
        assert!(err.contains("no source"), "{err}");
        let err = run(&cfg, "nope", "{}").unwrap_err();
        assert!(err.contains("unknown operation"));
        let root = temp_dir("inspect");
        let cfg = PluginConfig {
            root: root.clone(),
            out_dir: root.clone(),
            ..PluginConfig::default()
        };
        let err = run(&cfg, "inspect", "{}").unwrap_err();
        assert!(err.contains("could not read"));
        let _ = fs::remove_dir_all(root);
    }
}
