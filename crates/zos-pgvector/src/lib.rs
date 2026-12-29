//! ZOS FFI plugin for Postgres + pgvector.
//!
//! Operations:
//! - `health`  — connect through psql and inspect the `vector` extension.
//! - `init`    — create the vector extension, object table, and optional index.
//! - `embed`   — deterministic FNV-1a signed-token hash embedding.
//! - `upsert`  — insert/update objects and their embeddings.
//! - `search`  — cosine nearest-neighbour search using pgvector `<=>`.
//! - `plan`    — run `EXPLAIN (FORMAT JSON)` and return Postgres planner costs.
//! - `estimate` — estimate plugin data depth and scan speed in 8 KiB pages and
//!   persist the estimates as the `zos_plugin_tables` catalog table.
//! - `mount`    — scan local mount roots and parquet datasets on disk, read
//!   parquet metadata through pg_parquet, and load their page/speed estimates
//!   into the planner catalog table.
//! - `config` / `about` / `status` / `tile` — metadata and redacted config.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::{CStr, CString};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::raw::{c_char, c_void};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Map, Value};

const NAME: &str = "zos-pgvector";
const VERSION: &str = "0.1.0";
const DESCRIPTION: &str = "zos-pgvector — Postgres/pgvector plugin: embed, init, upsert, vector search, EXPLAIN planner costs, plugin/mount/parquet table page/speed estimates, and ZOS plugin introspection/realtime refresh";
const OPERATIONS: &[&str] = &[
    "status",
    "about",
    "tile",
    "config",
    "health",
    "init",
    "embed",
    "upsert",
    "search",
    "plan",
    "estimate",
    "mount",
    "plocate",
    "inodes",
    "introspect",
    "refresh",
    "realtime",
];

const DEFAULT_DIM: usize = 64;
const DEFAULT_LIMIT: usize = 10;
const DEFAULT_TABLE: &str = "zos_objects";
const DEFAULT_INDEX: &str = "hnsw";
const DEFAULT_CATALOG_TABLE: &str = "zos_plugin_tables";
const DEFAULT_PAGE_SIZE: f64 = 8192.0;
const DEFAULT_SEQ_PAGE_COST: f64 = 1.0;
const DEFAULT_CPU_TUPLE_COST: f64 = 0.01;
const DEFAULT_CPU_OPERATOR_COST: f64 = 0.0025;
const DEFAULT_STARTUP_MS: f64 = 0.05;
const DEFAULT_PAGE_MS: f64 = 0.02;
const DEFAULT_TUPLE_MS: f64 = 0.002;
const DEFAULT_MOUNT_ROOTS: &[&str] = &["~/tools", "~/git", "/mnt/data1/forgejo/repos"];
const DEFAULT_PLOCATE_DBS: &[&str] = &["/mnt/data3/locate/plocate.db", "/mnt/data3/mlocate/plocate-home.db"];
const DEFAULT_PLOCATE_TABLE: &str = "zos_plocate_paths";
const DEFAULT_INODE_TABLE: &str = "zos_inodes";
const DEFAULT_CHROOT_TABLE: &str = "zos_chroots";
const DEFAULT_CHROOT_DIR: &str = "/mnt/data3/chroot";
const DEFAULT_INODE_MAX_ENTRIES: u64 = 2_000_000;
const DEFAULT_INODE_MAX_DURATION_MS: u64 = 60_000;
const NO_PARALLEL_SQL: &str = "SET max_parallel_workers_per_gather = 0;\nSET max_parallel_maintenance_workers = 0;\nSET max_parallel_workers = 0;\n";
const DEFAULT_PARQUET_ROOTS: &[&str] = &[
    "~/git",
    "~/.local/state/zos",
    "~/.local/share/toolchain-analysis",
];
const DEFAULT_SCAN_MAX_DURATION_MS: u64 = 5_000;
const DEFAULT_SCAN_MAX_ENTRIES: u64 = 100_000;
const DEFAULT_MAX_PARQUET_FILES: usize = 5_000;
const DEFAULT_PARQUET_GROUP_THRESHOLD: usize = 8;
const PARQUET_EXCLUDES: &[&str] = &[
    "/site-packages/",
    "/vendor/",
    "/.venv/",
    "/env/lib/",
    "/target/",
    "/testdata/",
    "/tests/",
    "/parquet-testing/",
    "/nix/store/",
    "/.cache/",
];

#[derive(Clone, Debug)]
pub struct PluginConfig {
    psql: Option<String>,
    dsn: Option<String>,
    table: String,
    dim: usize,
    index: String,
    limit: usize,
    catalog_table: String,
    zos_bin: Option<String>,
    mount_paths: Vec<String>,
    parquet_roots: Vec<String>,
    scan_max_duration_ms: u64,
    scan_max_entries: u64,
    locate_parquet: bool,
    plocate_bin: Option<String>,
    plocate_dbs: Vec<String>,
    plocate_pattern: String,
    plocate_table: String,
    chroot_table: String,
    chroot_dir: String,
    chroot_roots: Vec<String>,
    inode_table: String,
    inode_roots: Vec<String>,
    inode_max_entries: u64,
    inode_max_duration_ms: u64,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            psql: None,
            dsn: None,
            table: DEFAULT_TABLE.to_string(),
            dim: DEFAULT_DIM,
            index: DEFAULT_INDEX.to_string(),
            limit: DEFAULT_LIMIT,
            catalog_table: DEFAULT_CATALOG_TABLE.to_string(),
            zos_bin: None,
            mount_paths: Vec::new(),
            parquet_roots: Vec::new(),
            scan_max_duration_ms: DEFAULT_SCAN_MAX_DURATION_MS,
            scan_max_entries: DEFAULT_SCAN_MAX_ENTRIES,
            locate_parquet: true,
            plocate_bin: None,
            plocate_dbs: Vec::new(),
            plocate_pattern: String::new(),
            plocate_table: DEFAULT_PLOCATE_TABLE.to_string(),
            chroot_table: DEFAULT_CHROOT_TABLE.to_string(),
            chroot_dir: DEFAULT_CHROOT_DIR.to_string(),
            chroot_roots: Vec::new(),
            inode_table: DEFAULT_INODE_TABLE.to_string(),
            inode_roots: Vec::new(),
            inode_max_entries: DEFAULT_INODE_MAX_ENTRIES,
            inode_max_duration_ms: DEFAULT_INODE_MAX_DURATION_MS,
        }
    }
}

fn string_array(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn nonempty_str<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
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

fn redact_dsn(dsn: &str) -> String {
    if dsn.contains("://") {
        return redact_url(dsn);
    }
    // Key/value libpq DSN: hide password=... values.
    let mut parts = Vec::new();
    let tokens: Vec<&str> = dsn.split_whitespace().collect();
    let mut skip_next = false;
    for token in tokens {
        if skip_next {
            parts.push("[redacted]");
            skip_next = false;
            continue;
        }
        if token.eq_ignore_ascii_case("password") {
            parts.push("password=[redacted]");
            skip_next = true;
        } else if token.to_ascii_lowercase().starts_with("password=") {
            parts.push("password=[redacted]");
        } else {
            parts.push(token);
        }
    }
    parts.join(" ")
}

fn apply_map(cfg: &mut PluginConfig, map: &Map<String, Value>) {
    if let Some(psql) = nonempty_str(map, "psql") {
        cfg.psql = Some(psql.to_string());
    }
    if let Some(dsn) = nonempty_str(map, "dsn")
        .or_else(|| nonempty_str(map, "database_url"))
        .or_else(|| nonempty_str(map, "url"))
    {
        cfg.dsn = Some(dsn.to_string());
    }
    if let Some(table) = nonempty_str(map, "table") {
        cfg.table = table.to_string();
    }
    if let Some(dim) = map.get("dim").and_then(Value::as_u64) {
        cfg.dim = dim.clamp(8, 4096) as usize;
    }
    if let Some(index) = nonempty_str(map, "index") {
        cfg.index = index.to_ascii_lowercase();
    }
    if let Some(limit) = map.get("limit").and_then(Value::as_u64) {
        cfg.limit = limit.clamp(1, 200) as usize;
    }
    if let Some(catalog_table) = nonempty_str(map, "catalog_table")
        .or_else(|| nonempty_str(map, "stats_table"))
    {
        cfg.catalog_table = catalog_table.to_string();
    }
    if let Some(zos) = nonempty_str(map, "zos").or_else(|| nonempty_str(map, "zos_bin")) {
        cfg.zos_bin = Some(zos.to_string());
    }
    if let Some(value) = map.get("mount_paths") {
        let paths = string_array(value);
        if !paths.is_empty() {
            cfg.mount_paths = paths;
        }
    }
    if let Some(value) = map.get("parquet_roots").or_else(|| map.get("parquet_paths")) {
        let paths = string_array(value);
        if !paths.is_empty() {
            cfg.parquet_roots = paths;
        }
    }
    if let Some(ms) = map
        .get("scan_max_duration_ms")
        .and_then(Value::as_u64)
    {
        cfg.scan_max_duration_ms = ms.clamp(0, 300_000);
    }
    if let Some(entries) = map.get("scan_max_entries").and_then(Value::as_u64) {
        cfg.scan_max_entries = entries.clamp(1, 10_000_000);
    }
    if let Some(locate) = map
        .get("locate_parquet")
        .and_then(Value::as_bool)
    {
        cfg.locate_parquet = locate;
    }
    if let Some(bin) = nonempty_str(map, "plocate_bin").or_else(|| nonempty_str(map, "locate_bin")) {
        cfg.plocate_bin = Some(bin.to_string());
    }
    if let Some(value) = map.get("plocate_dbs").or_else(|| map.get("locate_dbs")) {
        let dbs = string_array(value);
        if !dbs.is_empty() {
            cfg.plocate_dbs = dbs;
        }
    }
    if let Some(pattern) = nonempty_str(map, "plocate_pattern") {
        cfg.plocate_pattern = pattern.to_string();
    }
    if let Some(table) = nonempty_str(map, "plocate_table") {
        cfg.plocate_table = table.to_string();
    }
    if let Some(table) = nonempty_str(map, "chroot_table") {
        cfg.chroot_table = table.to_string();
    }
    if let Some(dir) = nonempty_str(map, "chroot_dir") {
        cfg.chroot_dir = dir.to_string();
    }
    if let Some(value) = map.get("chroot_roots") {
        let roots = string_array(value);
        if !roots.is_empty() {
            cfg.chroot_roots = roots;
        }
    }
    if let Some(table) = nonempty_str(map, "inode_table") {
        cfg.inode_table = table.to_string();
    }
    if let Some(value) = map.get("inode_roots") {
        let roots = string_array(value);
        if !roots.is_empty() {
            cfg.inode_roots = roots;
        }
    }
    if let Some(entries) = map.get("inode_max_entries").and_then(Value::as_u64) {
        cfg.inode_max_entries = entries.clamp(1, 10_000_000);
    }
    if let Some(ms) = map.get("inode_max_duration_ms").and_then(Value::as_u64) {
        cfg.inode_max_duration_ms = ms.clamp(0, 300_000);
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

fn config_with_input(config: &PluginConfig, map: &Map<String, Value>) -> PluginConfig {
    let mut cfg = config.clone();
    apply_map(&mut cfg, map);
    cfg
}

fn config_value(cfg: &PluginConfig) -> Value {
    json!({
        "psql": cfg.psql.clone().unwrap_or_else(|| "psql".to_string()),
        "dsn": cfg.dsn.as_deref().map(redact_dsn),
        "dsn_set": cfg.dsn.is_some(),
        "table": cfg.table,
        "dim": cfg.dim,
        "index": cfg.index,
        "limit": cfg.limit,
        "catalog_table": cfg.catalog_table,
        "zos": cfg.zos_bin.clone().unwrap_or_else(|| "zos".to_string()),
        "mount_paths": cfg.mount_paths,
        "parquet_roots": cfg.parquet_roots,
        "scan_max_duration_ms": cfg.scan_max_duration_ms,
        "scan_max_entries": cfg.scan_max_entries,
        "locate_parquet": cfg.locate_parquet,
        "plocate_bin": cfg.plocate_bin.clone().unwrap_or_else(|| "plocate".to_string()),
        "plocate_dbs": cfg.plocate_dbs,
        "plocate_pattern": cfg.plocate_pattern,
        "plocate_table": cfg.plocate_table,
        "chroot_table": cfg.chroot_table,
        "chroot_dir": cfg.chroot_dir,
        "chroot_roots": cfg.chroot_roots,
        "inode_table": cfg.inode_table,
        "inode_roots": cfg.inode_roots,
        "inode_max_entries": cfg.inode_max_entries,
        "inode_max_duration_ms": cfg.inode_max_duration_ms,
    })
}

// ------------------------------------------------------------------ embeddings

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

fn fnv1a64(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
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

fn vector_norm(vector: &[f64]) -> f64 {
    vector.iter().map(|value| value * value).sum::<f64>().sqrt()
}

fn parse_embedding_value(value: &Value, expected_dim: usize) -> Result<Vec<f64>, String> {
    let array = value
        .as_array()
        .ok_or_else(|| "embedding must be an array of numbers".to_string())?;
    if array.len() != expected_dim {
        return Err(format!(
            "embedding has {} dimensions, expected {}",
            array.len(),
            expected_dim
        ));
    }
    let mut vector = Vec::with_capacity(array.len());
    for item in array {
        let number = item
            .as_f64()
            .filter(|number| number.is_finite())
            .ok_or_else(|| "embedding contains a non-finite or non-numeric value".to_string())?;
        vector.push(number);
    }
    Ok(vector)
}

fn vector_literal(vector: &[f64]) -> String {
    let parts: Vec<String> = vector.iter().map(|value| format!("{value:.9}")).collect();
    format!("[{}]", parts.join(","))
}

// ------------------------------------------------------------------------ SQL

fn validate_ident(value: &str, what: &str) -> Result<(), String> {
    let mut chars = value.chars();
    let first = chars
        .next()
        .ok_or_else(|| format!("{what} must not be empty"))?;
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        || value.len() > 63
    {
        return Err(format!(
            "invalid {what} identifier '{value}' (use letters, digits, underscore; max 63 chars)"
        ));
    }
    Ok(())
}

fn validate_table(cfg: &PluginConfig) -> Result<(), String> {
    validate_ident(&cfg.table, "table")
}

fn validate_catalog_table(cfg: &PluginConfig) -> Result<(), String> {
    validate_ident(&cfg.catalog_table, "catalog_table")
}

fn index_name(table: &str) -> String {
    let candidate = format!("{table}_embedding_idx");
    candidate.chars().take(63).collect()
}

fn sql_literal(value: &str) -> String {
    let cleaned = value.replace('\0', "");
    format!("'{}'", cleaned.replace('\'', "''"))
}

fn jsonb_literal(value: &Value) -> String {
    format!("{}::jsonb", sql_literal(&value.to_string()))
}

fn sql_int(value: usize) -> String {
    value.to_string()
}

fn sql_float(value: f64) -> String {
    format!("{value:.6}")
}

fn search_select_sql(
    table: &str,
    vector: &[f64],
    limit: usize,
    min_score: f64,
) -> String {
    let vec = sql_literal(&vector_literal(vector));
    format!(
        "SELECT id, path, kind, source, (1 - (embedding <=> {vec}::vector))::float8 AS score, metadata \
         FROM {table} WHERE (1 - (embedding <=> {vec}::vector)) >= {} \
         ORDER BY embedding <=> {vec}::vector LIMIT {}",
        sql_float(min_score),
        sql_int(limit)
    )
}

fn search_sql(table: &str, vector: &[f64], limit: usize, min_score: f64) -> String {
    let inner = search_select_sql(table, vector, limit, min_score);
    format!(
        "SELECT COALESCE(jsonb_agg(row_to_json(t)), '[]'::jsonb)::text FROM ({inner}) t;"
    )
}

fn explain_sql(table: &str, vector: &[f64], limit: usize, min_score: f64) -> String {
    let inner = search_select_sql(table, vector, limit, min_score);
    format!("EXPLAIN (FORMAT JSON) {inner};")
}

fn init_sql(cfg: &PluginConfig) -> Result<String, String> {
    validate_table(cfg)?;
    if !matches!(cfg.index.as_str(), "hnsw" | "ivfflat" | "none") {
        return Err(format!(
            "invalid index '{}' (expected hnsw, ivfflat, or none)",
            cfg.index
        ));
    }
    let table = &cfg.table;
    let mut sql = String::new();
    sql.push_str("CREATE EXTENSION IF NOT EXISTS vector;\n");
    sql.push_str(&format!(
        "CREATE TABLE IF NOT EXISTS {table} (\n  id text PRIMARY KEY,\n  path text NOT NULL DEFAULT '',\n  kind text NOT NULL DEFAULT 'object',\n  source text NOT NULL DEFAULT '',\n  content text NOT NULL DEFAULT '',\n  metadata jsonb NOT NULL DEFAULT '{{}}'::jsonb,\n  embedding vector({}) NOT NULL\n);\n",
        cfg.dim
    ));
    let idx = index_name(table);
    match cfg.index.as_str() {
        "hnsw" => sql.push_str(&format!(
            "CREATE INDEX IF NOT EXISTS {idx} ON {table} USING hnsw (embedding vector_cosine_ops);\n"
        )),
        "ivfflat" => sql.push_str(&format!(
            "CREATE INDEX IF NOT EXISTS {idx} ON {table} USING ivfflat (embedding vector_cosine_ops) WITH (lists = 100);\n"
        )),
        _ => {}
    }
    Ok(sql)
}

fn psql_bin(cfg: &PluginConfig) -> String {
    cfg.psql
        .clone()
        .or_else(|| env::var("PSQL").ok().filter(|value| !value.trim().is_empty()))
        .unwrap_or_else(|| "psql".to_string())
}

fn effective_dsn(cfg: &PluginConfig) -> Option<String> {
    cfg.dsn
        .clone()
        .or_else(|| env::var("PGVECTOR_DSN").ok().filter(|value| !value.trim().is_empty()))
        .or_else(|| env::var("DATABASE_URL").ok().filter(|value| !value.trim().is_empty()))
}

fn psql_exec(cfg: &PluginConfig, sql: &str) -> Result<String, String> {
    let mut command = Command::new(psql_bin(cfg));
    command.args(["-X", "-q", "-At", "-v", "ON_ERROR_STOP=1"]);
    if let Some(dsn) = effective_dsn(cfg) {
        command.arg("--dbname").arg(&dsn);
    }
    command.arg("-f").arg("-");
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not run psql: {e}"))?;
    let write_result = if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(sql.as_bytes())
            .and_then(|_| stdin.flush())
    } else {
        Ok(())
    };
    let out = child
        .wait_with_output()
        .map_err(|e| format!("could not wait for psql: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        let detail = effective_dsn(cfg)
            .map(|dsn| detail.replace(&dsn, &redact_dsn(&dsn)))
            .unwrap_or(detail);
        return Err(format!("psql failed: {detail}"));
    }
    if let Err(e) = write_result {
        return Err(format!("could not send SQL to psql: {e}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn psql_json(cfg: &PluginConfig, sql: &str) -> Result<Value, String> {
    let text = psql_exec(cfg, sql)?;
    if text.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| format!("psql returned invalid JSON: {e}; output: {text}"))
}

// ------------------------------------------------------------------ operations

fn object_kind(path: &str) -> &'static str {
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

fn operation_embed(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    let text = nonempty_str(map, "text")
        .or_else(|| nonempty_str(map, "content"))
        .or_else(|| nonempty_str(map, "query"))
        .ok_or_else(|| "embed requires text, content, or query".to_string())?;
    let dim = map
        .get("dim")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(8, 4096) as usize)
        .unwrap_or(cfg.dim);
    let vector = hash_embedding(text, dim);
    let norm = vector_norm(&vector);
    Ok(json!({
        "ok": true,
        "algorithm": "fnv1a64-signed-token-hash",
        "dim": dim,
        "norm": (norm * 1e9).round() / 1e9,
        "embedding": vector,
    }))
}

fn operation_health(cfg: &PluginConfig) -> Result<Value, String> {
    let sql = "SELECT jsonb_build_object(\
        'server_version', current_setting('server_version'),\
        'pgvector_version', COALESCE((SELECT extversion FROM pg_extension WHERE extname = 'vector'), ''),\
        'vector_installed', EXISTS(SELECT 1 FROM pg_extension WHERE extname = 'vector')\
    )::text;";
    let value = psql_json(cfg, sql)?;
    let installed = value
        .get("vector_installed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(json!({
        "ok": installed,
        "connected": true,
        "vector_installed": installed,
        "server_version": value.get("server_version"),
        "pgvector_version": value.get("pgvector_version"),
        "table": cfg.table,
        "dim": cfg.dim,
    }))
}

fn operation_init(cfg: &PluginConfig) -> Result<Value, String> {
    let sql = init_sql(cfg)?;
    psql_exec(cfg, &sql)?;
    Ok(json!({
        "ok": true,
        "table": cfg.table,
        "dim": cfg.dim,
        "index": cfg.index,
        "sql": sql,
    }))
}

fn object_embedding(cfg: &PluginConfig, obj: &Map<String, Value>, content: &str) -> Result<Vec<f64>, String> {
    if let Some(value) = obj.get("embedding") {
        return parse_embedding_value(value, cfg.dim);
    }
    let vector = hash_embedding(content, cfg.dim);
    if vector_norm(&vector) == 0.0 {
        return Err("object content produced an empty embedding; provide embedding".to_string());
    }
    Ok(vector)
}

fn upsert_objects(cfg: &PluginConfig, objects: &[Map<String, Value>]) -> Result<Value, String> {
    if objects.is_empty() {
        return Err("upsert requires at least one object".to_string());
    }
    let mut all_ids = Vec::new();
    for chunk in objects.chunks(200) {
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        for obj in chunk {
            let path = obj.get("path").and_then(Value::as_str).unwrap_or("").to_string();
            let source = obj.get("source").and_then(Value::as_str).unwrap_or("").to_string();
            let content = obj
                .get("content")
                .and_then(Value::as_str)
                .or_else(|| obj.get("text").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let mut id = obj.get("id").and_then(Value::as_str).unwrap_or("").trim().to_string();
            if id.is_empty() {
                if !path.is_empty() {
                    id = if source.is_empty() {
                        path.clone()
                    } else {
                        format!("{source}:{path}")
                    };
                } else {
                    return Err("upsert object requires id or path".to_string());
                }
            }
            let kind = obj
                .get("kind")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| object_kind(&path))
                .to_string();
            let metadata = obj.get("metadata").cloned().unwrap_or_else(|| json!({}));
            let vector = object_embedding(cfg, obj, &content)?;
            rows.push(format!(
                "({}, {}, {}, {}, {}, {}, {}::vector)",
                sql_literal(&id),
                sql_literal(&path),
                sql_literal(&kind),
                sql_literal(&source),
                sql_literal(&content),
                jsonb_literal(&metadata),
                sql_literal(&vector_literal(&vector)),
            ));
            ids.push(id);
        }
        let table = &cfg.table;
        let sql = format!(
            "INSERT INTO {table} (id, path, kind, source, content, metadata, embedding) VALUES\n{}\n\
             ON CONFLICT (id) DO UPDATE SET path = EXCLUDED.path, kind = EXCLUDED.kind, source = EXCLUDED.source, \
             content = EXCLUDED.content, metadata = EXCLUDED.metadata, embedding = EXCLUDED.embedding\nRETURNING id;",
            rows.join(",\n")
        );
        let out = psql_exec(cfg, &sql)?;
        let returned: Vec<String> = out
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        if returned.len() == ids.len() {
            all_ids.extend(returned);
        } else {
            all_ids.extend(ids);
        }
    }
    Ok(json!({
        "ok": true,
        "upserted": objects.len(),
        "ids": all_ids,
        "table": cfg.table,
        "dim": cfg.dim,
    }))
}

fn operation_upsert(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_table(cfg)?;
    let objects: Vec<Map<String, Value>> = if let Some(items) = map.get("objects").and_then(Value::as_array) {
        items
            .iter()
            .filter_map(Value::as_object)
            .cloned()
            .collect()
    } else if map.contains_key("content") || map.contains_key("path") || map.contains_key("id") {
        vec![map.clone()]
    } else {
        Vec::new()
    };
    if objects.is_empty() {
        return Err("upsert requires objects: [{id, path, content, ...}]".to_string());
    }
    if objects.len() > 500 {
        return Err("upsert accepts at most 500 objects per call".to_string());
    }
    upsert_objects(cfg, &objects)
}

// ---------------------------------------------------------- ZOS introspection

fn zos_bin(cfg: &PluginConfig) -> String {
    cfg.zos_bin
        .clone()
        .or_else(|| env::var("ZOS_BIN").ok().filter(|value| !value.trim().is_empty()))
        .unwrap_or_else(|| "zos".to_string())
}

fn zos_json(cfg: &PluginConfig, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(zos_bin(cfg))
        .args(args)
        .env("ZOS_BIN", zos_bin(cfg))
        .output()
        .map_err(|e| format!("could not run zos {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("zos {} failed: {detail}", args.join(" ")));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err(format!("zos {} returned no JSON", args.join(" ")));
    }
    serde_json::from_str(&text).map_err(|e| format!("zos {} returned invalid JSON: {e}", args.join(" ")))
}

fn plugin_entries(value: &Value) -> Vec<Map<String, Value>> {
    match value {
        Value::Array(items) => items.iter().filter_map(Value::as_object).cloned().collect(),
        Value::Object(map) => map
            .get("plugins")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_object).cloned().collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn collect_zos_sources(
    cfg: &PluginConfig,
    map: &Map<String, Value>,
) -> Result<(Vec<Map<String, Value>>, Vec<Map<String, Value>>), String> {
    let include_registry = map
        .get("include_registry")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let include_host = map
        .get("include_host")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let registry = if let Some(value) = map.get("registry") {
        plugin_entries(value)
    } else if include_registry {
        plugin_entries(&zos_json(cfg, &["list", "--json"])?)
    } else {
        Vec::new()
    };
    let host = if let Some(value) = map.get("plugins").or_else(|| map.get("host_plugins")) {
        plugin_entries(value)
    } else if include_host {
        plugin_entries(&zos_json(cfg, &["plugin", "list", "--json"])?)
    } else {
        Vec::new()
    };
    Ok((registry, host))
}

fn plugin_string(map: &Map<String, Value>, key: &str) -> String {
    map.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn plugin_drivers(map: &Map<String, Value>) -> Vec<String> {
    map.get("drivers")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn build_plugin_objects(
    registry: &[Map<String, Value>],
    host: &[Map<String, Value>],
) -> Vec<Map<String, Value>> {
    let mut by_name: BTreeMap<String, (Option<Map<String, Value>>, Option<Map<String, Value>>)> =
        BTreeMap::new();
    for entry in registry {
        let name = plugin_string(entry, "name");
        if !name.is_empty() {
            by_name.entry(name).or_default().0 = Some(entry.clone());
        }
    }
    for entry in host {
        let name = plugin_string(entry, "name");
        if !name.is_empty() {
            by_name.entry(name).or_default().1 = Some(entry.clone());
        }
    }
    let mut objects = Vec::new();
    for (name, (reg, host_entry)) in by_name {
        let reg_ref = reg.as_ref();
        let host_ref = host_entry.as_ref();
        let version = host_ref
            .map(|entry| plugin_string(entry, "version"))
            .filter(|value| !value.is_empty())
            .or_else(|| {
                reg_ref
                    .map(|entry| plugin_string(entry, "version"))
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_else(|| "unknown".to_string());
        let registry_description = reg_ref
            .map(|entry| plugin_string(entry, "description"))
            .unwrap_or_default();
        let host_description = host_ref
            .map(|entry| plugin_string(entry, "description"))
            .unwrap_or_default();
        let description = if !host_description.is_empty() {
            host_description.clone()
        } else {
            registry_description.clone()
        };
        let host_version = host_ref.map(|entry| plugin_string(entry, "version"));
        let plugin_type = reg_ref
            .map(|entry| plugin_string(entry, "type"))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "plugin".to_string());
        let binary = reg_ref
            .map(|entry| plugin_string(entry, "binary"))
            .unwrap_or_default();
        let binary_state = reg_ref
            .map(|entry| plugin_string(entry, "binary_state"))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "-".to_string());
        let drivers = reg_ref.map(plugin_drivers).unwrap_or_default();
        let loaded = host_entry.is_some();
        let source = if loaded { "zos-server" } else { "zos-registry" };
        let path = if !binary.is_empty() && binary != "-" {
            binary.clone()
        } else {
            format!("plugins/{name}")
        };
        let mut content = format!(
            "ZOS plugin {name}\nversion: {version}\ntype: {plugin_type}\nloaded: {loaded}\n"
        );
        if !description.is_empty() {
            content.push_str(&format!("description: {description}\n"));
        }
        if !host_description.is_empty() && host_description != registry_description {
            content.push_str(&format!("loaded_description: {host_description}\n"));
        }
        if !drivers.is_empty() {
            content.push_str(&format!("drivers: {}\n", drivers.join(", ")));
        }
        if !binary.is_empty() {
            content.push_str(&format!("binary: {binary}\n"));
        }
        content.push_str(&format!("binary_state: {binary_state}\n"));
        let fingerprint = format!("{:016x}", fnv1a64(&content));
        let metadata = json!({
            "name": name,
            "version": version,
            "description": description,
            "host_description": host_description,
            "host_version": host_version,
            "loaded": loaded,
            "type": plugin_type,
            "binary": binary,
            "binary_state": binary_state,
            "drivers": drivers,
            "source": source,
            "fingerprint": fingerprint,
            "introspect": "zos",
        });
        objects.push(json!({
            "id": format!("zos-plugin:{name}"),
            "path": path,
            "kind": "zos-plugin",
            "source": source,
            "content": content,
            "metadata": metadata,
        }).as_object().cloned().unwrap_or_default());
    }
    objects
}

#[derive(Clone, Debug, Default)]
struct PluginDiff {
    new_ids: Vec<String>,
    updated_ids: Vec<String>,
    unchanged_ids: Vec<String>,
    removed_ids: Vec<String>,
}

fn diff_plugin_objects(
    existing: &BTreeMap<String, String>,
    current: &[Map<String, Value>],
) -> PluginDiff {
    let mut diff = PluginDiff::default();
    let mut current_ids = BTreeSet::new();
    for obj in current {
        let id = plugin_string(obj, "id");
        if id.is_empty() {
            continue;
        }
        current_ids.insert(id.clone());
        let fingerprint = obj
            .get("metadata")
            .and_then(|value| value.get("fingerprint"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match existing.get(&id) {
            None => diff.new_ids.push(id),
            Some(old) if old != fingerprint => diff.updated_ids.push(id),
            Some(_) => diff.unchanged_ids.push(id),
        }
    }
    diff.removed_ids = existing
        .keys()
        .filter(|id| !current_ids.contains(*id))
        .cloned()
        .collect();
    diff
}

fn plugin_names(ids: &[String]) -> Vec<String> {
    ids.iter()
        .map(|id| id.strip_prefix("zos-plugin:").unwrap_or(id).to_string())
        .collect()
}

fn existing_plugin_fingerprints(cfg: &PluginConfig) -> Result<BTreeMap<String, String>, String> {
    validate_table(cfg)?;
    let sql = format!(
        "SELECT COALESCE(jsonb_agg(jsonb_build_object('id', id, 'metadata', metadata)), '[]'::jsonb)::text FROM {} WHERE kind = 'zos-plugin';",
        cfg.table
    );
    let value = psql_json(cfg, &sql)?;
    let mut existing = BTreeMap::new();
    if let Some(rows) = value.as_array() {
        for row in rows {
            if let Some(id) = row.get("id").and_then(Value::as_str) {
                let fingerprint = row
                    .get("metadata")
                    .and_then(|value| value.get("fingerprint"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                existing.insert(id.to_string(), fingerprint);
            }
        }
    }
    Ok(existing)
}

fn delete_plugin_ids(cfg: &PluginConfig, ids: &[String]) -> Result<(), String> {
    for chunk in ids.chunks(200) {
        let list = chunk
            .iter()
            .map(|id| sql_literal(id))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "DELETE FROM {} WHERE kind = 'zos-plugin' AND id IN ({list});",
            cfg.table
        );
        psql_exec(cfg, &sql)?;
    }
    Ok(())
}

fn introspect_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_table(cfg)?;
    let (registry, host) = collect_zos_sources(cfg, map)?;
    let objects = build_plugin_objects(&registry, &host);
    if objects.is_empty() {
        return Err("zos introspection found no plugins in registry or host".to_string());
    }
    let dry_run = map
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let ids: Vec<String> = objects.iter().filter_map(|obj| obj.get("id").and_then(Value::as_str).map(str::to_string)).collect();
    let mut result = json!({
        "ok": true,
        "mode": "introspect",
        "table": cfg.table,
        "dim": cfg.dim,
        "plugins": objects.len(),
        "registered": registry.len(),
        "loaded": host.len(),
        "dry_run": dry_run,
        "plugin_names": plugin_names(&ids),
    });
    if dry_run {
        result["upserted"] = json!(0);
        result["ids"] = json!(ids);
        result["objects"] = json!(objects);
        return Ok(result);
    }
    let upsert = upsert_objects(cfg, &objects)?;
    result["upserted"] = upsert["upserted"].clone();
    result["ids"] = upsert["ids"].clone();
    Ok(result)
}

fn refresh_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_table(cfg)?;
    let (registry, host) = collect_zos_sources(cfg, map)?;
    let objects = build_plugin_objects(&registry, &host);
    if objects.is_empty() {
        return Err("zos refresh found no plugins in registry or host".to_string());
    }
    let existing = existing_plugin_fingerprints(cfg)?;
    let mut diff = diff_plugin_objects(&existing, &objects);
    let force = map
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if force {
        let moved: Vec<String> = diff.unchanged_ids.drain(..).collect();
        diff.updated_ids.extend(moved);
    }
    let upsert_maps: Vec<Map<String, Value>> = objects
        .iter()
        .filter(|obj| {
            let id = plugin_string(obj, "id");
            diff.new_ids.contains(&id) || diff.updated_ids.contains(&id)
        })
        .cloned()
        .collect();
    let mut upserted = 0u64;
    let mut ids = Vec::new();
    if !upsert_maps.is_empty() {
        let upsert = upsert_objects(cfg, &upsert_maps)?;
        upserted = upsert["upserted"].as_u64().unwrap_or(0);
        ids = upsert["ids"].as_array().cloned().unwrap_or_default();
    }
    let prune = map
        .get("prune")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut pruned = false;
    if prune && !diff.removed_ids.is_empty() {
        delete_plugin_ids(cfg, &diff.removed_ids)?;
        pruned = true;
    }
    let mut events = Vec::new();
    for id in &diff.new_ids {
        events.push(json!({"type": "new", "id": id, "name": id.strip_prefix("zos-plugin:").unwrap_or(id)}));
    }
    for id in &diff.updated_ids {
        events.push(json!({"type": "updated", "id": id, "name": id.strip_prefix("zos-plugin:").unwrap_or(id)}));
    }
    for id in &diff.removed_ids {
        events.push(json!({"type": "removed", "id": id, "name": id.strip_prefix("zos-plugin:").unwrap_or(id), "pruned": pruned}));
    }
    Ok(json!({
        "ok": true,
        "mode": "refresh",
        "table": cfg.table,
        "plugins": objects.len(),
        "registered": registry.len(),
        "loaded": host.len(),
        "new": plugin_names(&diff.new_ids),
        "updated": plugin_names(&diff.updated_ids),
        "unchanged": plugin_names(&diff.unchanged_ids),
        "removed": plugin_names(&diff.removed_ids),
        "upserted": upserted,
        "ids": ids,
        "pruned": pruned,
        "events": events,
    }))
}

fn realtime_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    let polls = map
        .get("polls")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 60) as usize)
        .unwrap_or(1);
    let interval_ms = map
        .get("interval_ms")
        .and_then(Value::as_u64)
        .unwrap_or(1000)
        .clamp(0, 60_000);
    let max_duration_ms = map.get("max_duration_ms").and_then(Value::as_u64).map(|value| value.min(300_000));
    let started = std::time::Instant::now();
    let mut events = Vec::new();
    let mut snapshots = Vec::new();
    let mut calls = 0u64;
    let mut total_new = 0u64;
    let mut total_updated = 0u64;
    let mut total_removed = 0u64;
    let mut last = Value::Null;
    for poll in 0..polls {
        if poll > 0 {
            if let Some(max_duration) = max_duration_ms {
                let elapsed = started.elapsed().as_millis() as u64;
                if elapsed >= max_duration {
                    break;
                }
                if interval_ms > 0 {
                    let sleep_for = interval_ms.min(max_duration - elapsed);
                    std::thread::sleep(std::time::Duration::from_millis(sleep_for));
                }
            } else if interval_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(interval_ms));
            }
        }
        let result = refresh_operation(cfg, map)?;
        calls += 1;
        let new_count = result["new"].as_array().map(|items| items.len()).unwrap_or(0) as u64;
        let updated_count = result["updated"].as_array().map(|items| items.len()).unwrap_or(0) as u64;
        let removed_count = result["removed"].as_array().map(|items| items.len()).unwrap_or(0) as u64;
        total_new += new_count;
        total_updated += updated_count;
        total_removed += removed_count;
        if let Some(items) = result["events"].as_array() {
            for event in items {
                let mut event = event.clone();
                event["poll"] = json!(poll + 1);
                events.push(event);
            }
        }
        snapshots.push(json!({
            "poll": poll + 1,
            "new": result["new"],
            "updated": result["updated"],
            "unchanged": result["unchanged"],
            "removed": result["removed"],
            "upserted": result["upserted"],
        }));
        last = result;
    }
    Ok(json!({
        "ok": true,
        "mode": "realtime",
        "table": cfg.table,
        "polls_requested": polls,
        "calls": calls,
        "interval_ms": interval_ms,
        "total_new": total_new,
        "total_updated": total_updated,
        "total_removed": total_removed,
        "events": events,
        "snapshots": snapshots,
        "last": last,
    }))
}

fn search_vector(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Vec<f64>, String> {
    if let Some(value) = map.get("embedding").or_else(|| map.get("query_embedding")) {
        let vector = parse_embedding_value(value, cfg.dim)?;
        if vector_norm(&vector) == 0.0 {
            return Err("embedding must have a non-zero norm".to_string());
        }
        return Ok(vector);
    }
    let query = nonempty_str(map, "query")
        .or_else(|| nonempty_str(map, "text"))
        .or_else(|| nonempty_str(map, "content"))
        .ok_or_else(|| "search requires query/text/content or embedding".to_string())?;
    let vector = hash_embedding(query, cfg.dim);
    if vector_norm(&vector) == 0.0 {
        return Err("query produced an empty embedding".to_string());
    }
    Ok(vector)
}

fn operation_search(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_table(cfg)?;
    let vector = search_vector(cfg, map)?;
    let limit = map
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 200) as usize)
        .unwrap_or(cfg.limit);
    let min_score = map
        .get("min_score")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(-1.0, 1.0);
    let sql = search_sql(&cfg.table, &vector, limit, min_score);
    let value = psql_json(cfg, &sql)?;
    let results = value.as_array().cloned().unwrap_or_default();
    Ok(json!({
        "ok": true,
        "table": cfg.table,
        "dim": cfg.dim,
        "limit": limit,
        "min_score": min_score,
        "count": results.len(),
        "results": results,
        "query_embedding": vector,
        "sql": sql,
    }))
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

fn extract_plan_root(value: &Value) -> Result<Value, String> {
    value
        .as_array()
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("Plan"))
        .cloned()
        .ok_or_else(|| "EXPLAIN did not return a Plan object".to_string())
}

fn plan_summary(sql: &str, root: Value) -> Value {
    let total_cost = root.get("Total Cost").and_then(Value::as_f64);
    let startup_cost = root.get("Startup Cost").and_then(Value::as_f64);
    let plan_rows = root.get("Plan Rows").and_then(Value::as_f64);
    let node_type = root.get("Node Type").and_then(Value::as_str);
    json!({
        "sql": sql,
        "total_cost": total_cost,
        "startup_cost": startup_cost,
        "plan_rows": plan_rows,
        "node_type": node_type,
        "plan": root,
    })
}

fn catalog_order_sql(order: &str) -> Result<&'static str, String> {
    match order.trim().to_ascii_lowercase().as_str() {
        "" | "cost" => Ok("total_cost DESC, plugin ASC"),
        "pages" => Ok("estimated_pages DESC, plugin ASC"),
        "rows" => Ok("estimated_rows DESC, plugin ASC"),
        "latency" | "speed" => Ok("latency_ms ASC, plugin ASC"),
        "name" | "plugin" => Ok("plugin ASC"),
        other => Err(format!(
            "invalid catalog order '{other}' (expected cost, pages, rows, latency, or name)"
        )),
    }
}

fn catalog_plan_select_sql(
    table: &str,
    order: &str,
    limit: usize,
    include_unloaded: bool,
) -> Result<String, String> {
    validate_ident(table, "catalog_table")?;
    let order_sql = catalog_order_sql(order)?;
    let filter = if include_unloaded { "" } else { " WHERE loaded" };
    Ok(format!(
        "SELECT plugin, estimated_rows AS rows, estimated_pages AS pages, row_bytes, data_bytes, \
         latency_ms, estimated_scan_ms, pages_per_ms, rows_per_ms, speed_source, \
         startup_cost, total_cost, cost_per_row FROM {table}{filter} \
         ORDER BY {order_sql} LIMIT {limit}"
    ))
}

fn explain_catalog_sql(
    table: &str,
    order: &str,
    limit: usize,
    include_unloaded: bool,
) -> Result<String, String> {
    let select = catalog_plan_select_sql(table, order, limit, include_unloaded)?;
    Ok(format!("EXPLAIN (FORMAT JSON) {select};") )
}

fn estimate_catalog_ddl(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (\n  plugin text PRIMARY KEY,\n  id text NOT NULL,\n  \
         estimated_rows bigint NOT NULL,\n  estimated_pages bigint NOT NULL,\n  \
         row_bytes bigint NOT NULL,\n  data_bytes bigint NOT NULL,\n  \
         latency_ms double precision NOT NULL,\n  estimated_scan_ms double precision NOT NULL,\n  \
         pages_per_ms double precision NOT NULL,\n  rows_per_ms double precision NOT NULL,\n  \
         speed_source text NOT NULL,\n  startup_cost double precision NOT NULL,\n  \
         total_cost double precision NOT NULL,\n  cost_per_row double precision NOT NULL,\n  \
         loaded boolean NOT NULL,\n  type text NOT NULL,\n  binary_state text NOT NULL,\n  \
         drivers jsonb NOT NULL DEFAULT '[]'::jsonb,\n  metadata jsonb NOT NULL DEFAULT '{{}}'::jsonb,\n  \
         updated_at timestamptz NOT NULL DEFAULT now()\n);\n"
    )
}

#[derive(Clone, Debug)]
struct PluginEstimate {
    plugin: String,
    id: String,
    loaded: bool,
    plugin_type: String,
    binary_state: String,
    drivers: Value,
    rows: u64,
    pages: u64,
    row_bytes: u64,
    data_bytes: u64,
    startup_ms: f64,
    estimated_scan_ms: f64,
    pages_per_ms: f64,
    rows_per_ms: f64,
    speed_source: String,
    startup_cost: f64,
    total_cost: f64,
    cost_per_row: f64,
    operations: Vec<String>,
    probe_ms: Option<f64>,
    probe_ok: Option<bool>,
    probe_error: Option<String>,
    metadata: Value,
}

impl PluginEstimate {
    fn to_json(&self) -> Value {
        json!({
            "plugin": self.plugin,
            "id": self.id,
            "rows": self.rows,
            "pages": self.pages,
            "row_bytes": self.row_bytes,
            "data_bytes": self.data_bytes,
            "operations": self.operations,
            "latency_ms": round4(self.startup_ms),
            "estimated_scan_ms": round6(self.estimated_scan_ms),
            "pages_per_ms": round6(self.pages_per_ms),
            "rows_per_ms": round6(self.rows_per_ms),
            "speed_source": self.speed_source,
            "startup_cost": round4(self.startup_cost),
            "total_cost": round4(self.total_cost),
            "cost_per_row": round4(self.cost_per_row),
            "loaded": self.loaded,
            "type": self.plugin_type,
            "binary_state": self.binary_state,
            "drivers": self.drivers,
            "probe_ok": self.probe_ok,
            "probe_ms": self.probe_ms.map(round4),
            "probe_error": self.probe_error,
        })
    }
}

fn estimate_override<'a>(
    overrides: Option<&'a Value>,
    plugin: &str,
    id: &str,
) -> Option<&'a Map<String, Value>> {
    let object = overrides?.as_object()?;
    object
        .get(id)
        .or_else(|| object.get(plugin))
        .and_then(Value::as_object)
}

struct ProbeResult {
    ms: f64,
    bytes: usize,
    operations: Vec<String>,
    ok: bool,
    error: Option<String>,
}

fn probe_plugin(cfg: &PluginConfig, name: &str, operation: &str) -> ProbeResult {
    let started = std::time::Instant::now();
    let output = Command::new(zos_bin(cfg))
        .args(["invoke", name, operation, "{}"])
        .env("ZOS_BIN", zos_bin(cfg))
        .output();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    match output {
        Err(e) => ProbeResult {
            ms,
            bytes: 0,
            operations: Vec::new(),
            ok: false,
            error: Some(format!("could not run zos invoke: {e}")),
        },
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let parsed: Option<Value> = serde_json::from_str(&stdout).ok();
            let operations = parsed
                .as_ref()
                .and_then(|value| value.get("operations"))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let plugin_ok = parsed
                .as_ref()
                .and_then(|value| value.get("ok"))
                .and_then(Value::as_bool);
            let ok = plugin_ok.unwrap_or(out.status.success() && !stdout.is_empty());
            let error = if ok {
                None
            } else {
                parsed
                    .as_ref()
                    .and_then(|value| value.get("error"))
                    .and_then(Value::as_str)
                    .map(|text| truncate_text(text, 240))
                    .or_else(|| {
                        let detail = if !stderr.is_empty() { stderr } else { stdout.clone() };
                        if detail.is_empty() {
                            Some("empty probe response".to_string())
                        } else {
                            Some(truncate_text(&detail, 240))
                        }
                    })
            };
            ProbeResult {
                ms,
                bytes: stdout.len(),
                operations,
                ok,
                error,
            }
        }
    }
}

fn metadata_string(metadata: &Value, key: &str) -> String {
    metadata
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn metadata_u64(map: &Map<String, Value>, key: &str) -> Option<u64> {
    map.get(key).and_then(Value::as_u64)
}

fn metadata_f64(map: &Map<String, Value>, key: &str) -> Option<f64> {
    map.get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
}

fn build_plugin_estimates(
    cfg: &PluginConfig,
    map: &Map<String, Value>,
    objects: &[Map<String, Value>],
) -> (Vec<PluginEstimate>, usize) {
    let probe = map
        .get("probe")
        .or_else(|| map.get("measure"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let probe_operation = nonempty_str(map, "probe_operation").unwrap_or("about");
    let overrides = map.get("overrides");
    let page_size = map
        .get("page_size")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1024, 1_048_576) as f64)
        .unwrap_or(DEFAULT_PAGE_SIZE);
    let mut estimates = Vec::with_capacity(objects.len());
    let mut probed = 0usize;
    for obj in objects {
        let id = plugin_string(obj, "id");
        let plugin = id.strip_prefix("zos-plugin:").unwrap_or(&id).to_string();
        let content = obj.get("content").and_then(Value::as_str).unwrap_or("");
        let metadata = obj.get("metadata").cloned().unwrap_or_else(|| json!({}));
        let loaded = metadata.get("loaded").and_then(Value::as_bool).unwrap_or(false);
        let plugin_type = metadata_string(&metadata, "type");
        let binary_state = metadata_string(&metadata, "binary_state");
        let drivers = metadata.get("drivers").cloned().unwrap_or_else(|| json!([]));
        let mut operations: Vec<String> = metadata
            .get("operations")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let mut probe_ms = None;
        let mut probe_ok = None;
        let mut probe_error = None;
        let mut probe_bytes = 0usize;
        if probe && loaded {
            probed += 1;
            let result = probe_plugin(cfg, &plugin, probe_operation);
            probe_ms = Some(result.ms);
            probe_ok = Some(result.ok);
            probe_error = result.error;
            probe_bytes = result.bytes;
            if !result.operations.is_empty() {
                operations = result.operations;
            }
        }
        let override_map = estimate_override(overrides, &plugin, &id);
        if let Some(ov) = override_map {
            if let Some(items) = ov.get("operations").and_then(Value::as_array) {
                operations = items.iter().filter_map(Value::as_str).map(str::to_string).collect();
            }
        }
        let mut data_bytes = content.len() as u64
            + obj.get("metadata").map(|value| value.to_string().len()).unwrap_or(0) as u64
            + probe_bytes as u64;
        if let Some(ov) = override_map {
            if let Some(value) = metadata_u64(ov, "data_bytes") {
                data_bytes = value;
            }
        }
        let override_rows = override_map
            .and_then(|ov| metadata_u64(ov, "rows").or_else(|| metadata_u64(ov, "estimated_rows")));
        let rows = override_rows.unwrap_or_else(|| (operations.len().max(1)) as u64);
        let override_row_bytes = override_map.and_then(|ov| metadata_u64(ov, "row_bytes"));
        let row_bytes = override_row_bytes.unwrap_or_else(|| {
            if rows > 0 {
                data_bytes.div_ceil(rows)
            } else {
                data_bytes
            }
        });
        if override_rows.is_some() || override_row_bytes.is_some() {
            data_bytes = rows.saturating_mul(row_bytes);
        }
        let pages = override_map
            .and_then(|ov| metadata_u64(ov, "pages").or_else(|| metadata_u64(ov, "estimated_pages")))
            .unwrap_or_else(|| ((data_bytes as f64 / page_size).ceil() as u64).max(1));
        let override_latency = override_map
            .and_then(|ov| metadata_f64(ov, "latency_ms").or_else(|| metadata_f64(ov, "startup_ms")));
        let latency_ms = override_latency
            .or(probe_ms)
            .unwrap_or(DEFAULT_STARTUP_MS);
        let speed_source = if override_latency.is_some() {
            "observed"
        } else if probe_ok == Some(true) {
            "measured"
        } else {
            "estimated"
        };
        let estimated_scan_ms = latency_ms
            + pages as f64 * DEFAULT_PAGE_MS
            + rows as f64 * DEFAULT_TUPLE_MS;
        let scan = estimated_scan_ms.max(1e-6);
        let pages_per_ms = pages as f64 / scan;
        let rows_per_ms = rows as f64 / scan;
        let startup_cost = latency_ms;
        let total_cost = startup_cost
            + pages as f64 * DEFAULT_SEQ_PAGE_COST
            + rows as f64 * (DEFAULT_CPU_TUPLE_COST + DEFAULT_CPU_OPERATOR_COST);
        let cost_per_row = total_cost / rows.max(1) as f64;
        estimates.push(PluginEstimate {
            plugin,
            id,
            loaded,
            plugin_type,
            binary_state,
            drivers,
            rows,
            pages,
            row_bytes,
            data_bytes,
            startup_ms: latency_ms,
            estimated_scan_ms,
            pages_per_ms,
            rows_per_ms,
            speed_source: speed_source.to_string(),
            startup_cost,
            total_cost,
            cost_per_row,
            operations,
            probe_ms,
            probe_ok,
            probe_error,
            metadata,
        });
    }
    (estimates, probed)
}

fn estimate_upsert_sql(table: &str, chunk: &[PluginEstimate]) -> String {
    let values = chunk
        .iter()
        .map(|est| {
            format!(
                "({}, {}, {}, {}, {}, {}, {:.6}, {:.6}, {:.6}, {:.6}, {}, {:.6}, {:.6}, {:.6}, {}, {}, {}, {}, {})",
                sql_literal(&est.plugin),
                sql_literal(&est.id),
                est.rows,
                est.pages,
                est.row_bytes,
                est.data_bytes,
                est.startup_ms,
                est.estimated_scan_ms,
                est.pages_per_ms,
                est.rows_per_ms,
                sql_literal(&est.speed_source),
                est.startup_cost,
                est.total_cost,
                est.cost_per_row,
                est.loaded,
                sql_literal(&est.plugin_type),
                sql_literal(&est.binary_state),
                jsonb_literal(&est.drivers),
                jsonb_literal(&est.metadata),
            )
        })
        .collect::<Vec<_>>()
        .join(",\n");
    format!(
        "INSERT INTO {table} (plugin, id, estimated_rows, estimated_pages, row_bytes, data_bytes, \
         latency_ms, estimated_scan_ms, pages_per_ms, rows_per_ms, speed_source, \
         startup_cost, total_cost, cost_per_row, loaded, type, binary_state, drivers, metadata) \
         VALUES\n{values}\nON CONFLICT (plugin) DO UPDATE SET id = EXCLUDED.id, \
         estimated_rows = EXCLUDED.estimated_rows, estimated_pages = EXCLUDED.estimated_pages, \
         row_bytes = EXCLUDED.row_bytes, data_bytes = EXCLUDED.data_bytes, \
         latency_ms = EXCLUDED.latency_ms, estimated_scan_ms = EXCLUDED.estimated_scan_ms, \
         pages_per_ms = EXCLUDED.pages_per_ms, rows_per_ms = EXCLUDED.rows_per_ms, \
         speed_source = EXCLUDED.speed_source, startup_cost = EXCLUDED.startup_cost, \
         total_cost = EXCLUDED.total_cost, cost_per_row = EXCLUDED.cost_per_row, \
         loaded = EXCLUDED.loaded, type = EXCLUDED.type, binary_state = EXCLUDED.binary_state, \
         drivers = EXCLUDED.drivers, metadata = EXCLUDED.metadata, updated_at = now();"
    )
}

fn estimate_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_table(cfg)?;
    validate_catalog_table(cfg)?;
    let (registry, host) = collect_zos_sources(cfg, map)?;
    let objects = build_plugin_objects(&registry, &host);
    if objects.is_empty() {
        return Err("zos estimate found no plugins in registry or host".to_string());
    }
    let (estimates, probed) = build_plugin_estimates(cfg, map, &objects);
    let measured = estimates
        .iter()
        .filter(|est| est.speed_source == "measured")
        .count();
    let dry_run = map
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let ddl = estimate_catalog_ddl(&cfg.catalog_table);
    if !dry_run {
        psql_exec(cfg, &ddl)?;
        for chunk in estimates.chunks(100) {
            let sql = estimate_upsert_sql(&cfg.catalog_table, chunk);
            psql_exec(cfg, &sql)?;
        }
        psql_exec(cfg, &format!("ANALYZE {};", cfg.catalog_table))?;
    }
    let limit = map
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 200) as usize)
        .unwrap_or(cfg.limit);
    let order = nonempty_str(map, "order").unwrap_or("cost");
    let include_unloaded = map
        .get("include_unloaded")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let catalog_sql = explain_catalog_sql(&cfg.catalog_table, order, limit, include_unloaded)?;
    let catalog_plan = if dry_run {
        Value::Null
    } else {
        let value = psql_json(cfg, &catalog_sql)?;
        let root = extract_plan_root(&value)?;
        plan_summary(&catalog_sql, root)
    };
    let tables: Vec<Value> = estimates.iter().map(PluginEstimate::to_json).collect();
    let total_rows: u64 = estimates.iter().map(|est| est.rows).sum();
    let total_pages: u64 = estimates.iter().map(|est| est.pages).sum();
    let total_data_bytes: u64 = estimates.iter().map(|est| est.data_bytes).sum();
    Ok(json!({
        "ok": true,
        "mode": "estimate",
        "catalog_table": cfg.catalog_table,
        "dry_run": dry_run,
        "page_size": DEFAULT_PAGE_SIZE as u64,
        "plugins": estimates.len(),
        "probed": probed,
        "measured": measured,
        "total_rows": total_rows,
        "total_pages": total_pages,
        "total_data_bytes": total_data_bytes,
        "planner": {
            "seq_page_cost": DEFAULT_SEQ_PAGE_COST,
            "cpu_tuple_cost": DEFAULT_CPU_TUPLE_COST,
            "cpu_operator_cost": DEFAULT_CPU_OPERATOR_COST,
            "startup_ms": DEFAULT_STARTUP_MS,
            "page_ms": DEFAULT_PAGE_MS,
            "tuple_ms": DEFAULT_TUPLE_MS,
        },
        "catalog_plan": catalog_plan,
        "tables": tables,
        "sql": {"create": ddl, "analyze": format!("ANALYZE {};", cfg.catalog_table)},
    }))
}

// ------------------------------------------------------------------- mounts

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home);
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[derive(Clone, Debug, Default)]
struct MountScan {
    files: u64,
    dirs: u64,
    symlinks: u64,
    entries: u64,
    bytes: u64,
    git_dirs: u64,
    parquet: Vec<String>,
    elapsed_ms: f64,
    truncated: bool,
}

fn scan_mount(root: &Path, max_entries: u64, max_duration_ms: u64) -> Result<MountScan, String> {
    let root_meta = fs::metadata(root)
        .map_err(|e| format!("could not stat mount {}: {e}", path_string(root)))?;
    let started = std::time::Instant::now();
    let mut scan = MountScan::default();
    if root_meta.is_file() {
        scan.files = 1;
        scan.entries = 1;
        scan.bytes = root_meta.len();
        if root
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("parquet"))
            .unwrap_or(false)
        {
            scan.parquet.push(path_string(root));
        }
        scan.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        return Ok(scan);
    }
    if !root_meta.is_dir() {
        return Err(format!("mount path is not a directory or file: {}", path_string(root)));
    }
    let mut stack = vec![root.to_path_buf()];
    let mut last_check = 0u64;
    while let Some(dir) = stack.pop() {
        if scan.entries >= max_entries
            || started.elapsed().as_millis() as u64 >= max_duration_ms
        {
            scan.truncated = true;
            break;
        }
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let md = match fs::symlink_metadata(&path) {
                Ok(md) => md,
                Err(_) => continue,
            };
            let ft = md.file_type();
            if ft.is_dir() {
                scan.entries += 1;
                scan.dirs += 1;
                if path.file_name().and_then(|name| name.to_str()) == Some(".git") {
                    scan.git_dirs += 1;
                }
                stack.push(path);
            } else if ft.is_symlink() {
                scan.entries += 1;
                scan.symlinks += 1;
                scan.bytes = scan.bytes.saturating_add(md.len());
            } else if ft.is_file() {
                scan.entries += 1;
                scan.files += 1;
                scan.bytes = scan.bytes.saturating_add(md.len());
                if path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("parquet"))
                    .unwrap_or(false)
                    && scan.parquet.len() < DEFAULT_MAX_PARQUET_FILES
                {
                    scan.parquet.push(path_string(&path));
                }
            }
            if scan.entries >= max_entries {
                scan.truncated = true;
                break;
            }
            if scan.entries.wrapping_sub(last_check) >= 256 {
                last_check = scan.entries;
                if started.elapsed().as_millis() as u64 >= max_duration_ms {
                    scan.truncated = true;
                    break;
                }
            }
        }
    }
    scan.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(scan)
}

#[derive(Clone, Debug, Default)]
struct ParquetGroup {
    count: usize,
    paths: Vec<String>,
    samples: Vec<String>,
}

fn is_noise_parquet(path: &str) -> bool {
    PARQUET_EXCLUDES
        .iter()
        .any(|needle| path.contains(needle))
}

fn discover_locate_parquet(threshold: usize) -> BTreeMap<String, ParquetGroup> {
    let mut groups: BTreeMap<String, ParquetGroup> = BTreeMap::new();
    let child = Command::new("locate")
        .arg("*.parquet")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(_) => return groups,
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.wait();
        return groups;
    };
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        let path = line.trim();
        if path.is_empty() || is_noise_parquet(path) {
            continue;
        }
        let Some(parent) = Path::new(path).parent().and_then(|p| p.to_str()) else {
            continue;
        };
        let group = groups
            .entry(parent.to_string())
            .or_insert_with(ParquetGroup::default);
        group.count += 1;
        if group.paths.len() < threshold {
            group.paths.push(path.to_string());
        }
        if group.samples.len() < 3 {
            group.samples.push(path.to_string());
        }
    }
    let _ = child.wait();
    groups
}

fn walk_parquet_root(root: &Path, out: &mut Vec<String>, max: usize) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        if out.len() >= max {
            break;
        }
        let md = match fs::symlink_metadata(&path) {
            Ok(md) => md,
            Err(_) => continue,
        };
        if md.file_type().is_symlink() {
            continue;
        }
        if md.is_dir() {
            if let Ok(rd) = fs::read_dir(&path) {
                for entry in rd.flatten() {
                    stack.push(entry.path());
                }
            }
        } else if md.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("parquet"))
                .unwrap_or(false)
        {
            out.push(path_string(&path));
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ParquetMeta {
    num_rows: Option<u64>,
    num_row_groups: Option<u64>,
    created_by: Option<String>,
    format_version: Option<String>,
}

fn parquet_metadata_sql(paths: &[String]) -> String {
    let selects = paths
        .iter()
        .map(|path| format!("SELECT * FROM parquet.file_metadata({})", sql_literal(path)))
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    format!(
        "SELECT COALESCE(jsonb_agg(jsonb_build_object('uri', uri, 'num_rows', num_rows, \
         'num_row_groups', num_row_groups, 'created_by', created_by, \
         'format_version', format_version)), '[]'::jsonb)::text FROM ({selects}) t;"
    )
}

fn insert_parquet_rows(
    value: &Value,
    map: &mut BTreeMap<String, ParquetMeta>,
) -> usize {
    let mut added = 0usize;
    if let Some(rows) = value.as_array() {
        for row in rows {
            let Some(uri) = row.get("uri").and_then(Value::as_str) else {
                continue;
            };
            map.insert(
                uri.to_string(),
                ParquetMeta {
                    num_rows: row.get("num_rows").and_then(Value::as_u64),
                    num_row_groups: row.get("num_row_groups").and_then(Value::as_u64),
                    created_by: row
                        .get("created_by")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    format_version: row
                        .get("format_version")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                },
            );
            added += 1;
        }
    }
    added
}

fn fetch_parquet_metadata(
    cfg: &PluginConfig,
    paths: &[String],
) -> Result<BTreeMap<String, ParquetMeta>, String> {
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let _ = psql_exec(cfg, "CREATE EXTENSION IF NOT EXISTS pg_parquet;");
    let mut map = BTreeMap::new();
    let mut last_error: Option<String> = None;
    for chunk in paths.chunks(100) {
        match psql_json(cfg, &parquet_metadata_sql(chunk)) {
            Ok(value) => {
                insert_parquet_rows(&value, &mut map);
            }
            Err(error) => {
                last_error = Some(error);
                for path in chunk {
                    match psql_json(cfg, &parquet_metadata_sql(std::slice::from_ref(path))) {
                        Ok(value) => {
                            insert_parquet_rows(&value, &mut map);
                        }
                        Err(error) => last_error = Some(error),
                    }
                }
            }
        }
    }
    if map.is_empty() {
        if let Some(error) = last_error {
            return Err(error);
        }
    }
    Ok(map)
}

#[derive(Clone, Debug)]
struct ParquetCandidate {
    path: String,
    files: u64,
    sample_paths: Vec<String>,
    grouped: bool,
}

fn collect_parquet_candidates(
    cfg: &PluginConfig,
    map: &Map<String, Value>,
    extra_paths: &[String],
) -> (Vec<ParquetCandidate>, bool) {
    let locate_enabled = map
        .get("locate")
        .or_else(|| map.get("locate_parquet"))
        .and_then(Value::as_bool)
        .unwrap_or(cfg.locate_parquet);
    let threshold = map
        .get("parquet_group_threshold")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(2, 500) as usize)
        .unwrap_or(DEFAULT_PARQUET_GROUP_THRESHOLD);
    let max_files = map
        .get("max_parquet_files")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 100_000) as usize)
        .unwrap_or(DEFAULT_MAX_PARQUET_FILES);

    let mut candidates: BTreeMap<String, ParquetCandidate> = BTreeMap::new();
    let mut grouped_dirs = BTreeSet::new();
    if locate_enabled {
        let groups = discover_locate_parquet(threshold);
        for (dir, group) in groups {
            if group.count <= threshold {
                for path in group.paths {
                    if !Path::new(&path).is_file() {
                        continue;
                    }
                    let candidate = ParquetCandidate {
                        path: path.clone(),
                        files: 1,
                        sample_paths: vec![path.clone()],
                        grouped: false,
                    };
                    candidates.insert(path, candidate);
                }
            } else {
                grouped_dirs.insert(dir.clone());
                let samples: Vec<String> = group
                    .samples
                    .into_iter()
                    .filter(|path| Path::new(path).is_file())
                    .collect();
                if samples.is_empty() {
                    continue;
                }
                let key = format!("group:{dir}");
                candidates.insert(
                    key,
                    ParquetCandidate {
                        path: dir,
                        files: group.count as u64,
                        sample_paths: samples,
                        grouped: true,
                    },
                );
            }
        }
    }

    let mut explicit_roots: Vec<String> = map
        .get("parquet_paths")
        .or_else(|| map.get("parquet"))
        .map(string_array)
        .unwrap_or_default();
    if explicit_roots.is_empty() {
        if cfg.parquet_roots.is_empty() {
            explicit_roots = DEFAULT_PARQUET_ROOTS
                .iter()
                .map(|value| value.to_string())
                .collect();
        } else {
            explicit_roots = cfg.parquet_roots.clone();
        }
    }
    let mut explicit_files: BTreeSet<String> = extra_paths.iter().cloned().collect();
    for root in &explicit_roots {
        let expanded = expand_tilde(root);
        let md = match fs::symlink_metadata(&expanded) {
            Ok(md) => md,
            Err(_) => continue,
        };
        if md.is_file() {
            explicit_files.insert(path_string(&expanded));
        } else if md.is_dir() {
            let mut found = Vec::new();
            walk_parquet_root(&expanded, &mut found, max_files);
            explicit_files.extend(found);
        }
    }
    for path in explicit_files {
        if !Path::new(&path).is_file() {
            continue;
        }
        if let Some(parent) = Path::new(&path).parent().and_then(|p| p.to_str()) {
            if grouped_dirs.contains(parent) {
                continue;
            }
        }
        let candidate = ParquetCandidate {
            path: path.clone(),
            files: 1,
            sample_paths: vec![path.clone()],
            grouped: false,
        };
        candidates.insert(path, candidate);
    }
    let truncated = candidates.len() > max_files;
    let list: Vec<ParquetCandidate> = candidates.into_values().take(max_files).collect();
    (list, truncated)
}

fn estimate_for_source(
    plugin: String,
    id: String,
    plugin_type: &str,
    rows: u64,
    row_bytes: u64,
    data_bytes: u64,
    latency_ms: f64,
    speed_source: &str,
    metadata: Value,
) -> PluginEstimate {
    let rows = rows.max(1);
    let data_bytes = data_bytes.max(1);
    let row_bytes = row_bytes.max(1);
    let pages = ((data_bytes as f64 / DEFAULT_PAGE_SIZE).ceil() as u64).max(1);
    let latency_ms = latency_ms.max(DEFAULT_STARTUP_MS);
    let estimated_scan_ms = latency_ms + pages as f64 * DEFAULT_PAGE_MS + rows as f64 * DEFAULT_TUPLE_MS;
    let scan = estimated_scan_ms.max(1e-6);
    let startup_cost = latency_ms;
    let total_cost = startup_cost
        + pages as f64 * DEFAULT_SEQ_PAGE_COST
        + rows as f64 * (DEFAULT_CPU_TUPLE_COST + DEFAULT_CPU_OPERATOR_COST);
    PluginEstimate {
        plugin,
        id,
        loaded: true,
        plugin_type: plugin_type.to_string(),
        binary_state: "-".to_string(),
        drivers: json!([]),
        rows,
        pages,
        row_bytes,
        data_bytes,
        startup_ms: latency_ms,
        estimated_scan_ms,
        pages_per_ms: pages as f64 / scan,
        rows_per_ms: rows as f64 / scan,
        speed_source: speed_source.to_string(),
        startup_cost,
        total_cost,
        cost_per_row: total_cost / rows as f64,
        operations: Vec::new(),
        probe_ms: None,
        probe_ok: None,
        probe_error: None,
        metadata,
    }
}

fn build_parquet_estimates(
    candidates: Vec<ParquetCandidate>,
    metadata: &BTreeMap<String, ParquetMeta>,
    metadata_error: Option<&str>,
) -> Vec<PluginEstimate> {
    let mut estimates = Vec::new();
    for candidate in candidates {
        let mut sample_bytes = 0u64;
        let mut sample_rows = 0u64;
        let mut sample_count = 0u64;
        let mut rows_known = true;
        let mut num_row_groups = 0u64;
        let mut created_by: Option<String> = None;
        let mut format_version: Option<String> = None;
        for path in &candidate.sample_paths {
            let size = match fs::metadata(path) {
                Ok(md) if md.is_file() => md.len(),
                _ => continue,
            };
            let meta = metadata.get(path);
            let rows = match meta.and_then(|item| item.num_rows) {
                Some(rows) => rows,
                None => {
                    rows_known = false;
                    (size / 128).max(1)
                }
            };
            sample_bytes = sample_bytes.saturating_add(size);
            sample_rows = sample_rows.saturating_add(rows.max(1));
            sample_count += 1;
            if let Some(item) = meta {
                if let Some(groups) = item.num_row_groups {
                    num_row_groups = num_row_groups.saturating_add(groups);
                }
                if created_by.is_none() {
                    created_by = item.created_by.clone();
                }
                if format_version.is_none() {
                    format_version = item.format_version.clone();
                }
            }
        }
        if sample_count == 0 {
            continue;
        }
        let avg_bytes = sample_bytes / sample_count;
        let avg_rows = (sample_rows / sample_count).max(1);
        let files = candidate.files.max(1);
        let data_bytes = if candidate.grouped {
            avg_bytes.saturating_mul(files).max(1)
        } else {
            avg_bytes.max(1)
        };
        let rows = if candidate.grouped {
            ((avg_rows as f64) * files as f64).round().max(1.0) as u64
        } else {
            avg_rows
        };
        let row_bytes = data_bytes.div_ceil(rows).max(1);
        let plugin = format!("parquet:{}", candidate.path);
        let metadata_json = json!({
            "source_type": "parquet",
            "path": candidate.path,
            "grouped": candidate.grouped,
            "file_count": files,
            "sampled_files": candidate.sample_paths,
            "sample_count": sample_count,
            "metadata_backend": if metadata_error.is_none() { "pg_parquet" } else { "filesystem" },
            "metadata_error": metadata_error,
            "rows_estimated": !rows_known || candidate.grouped,
            "num_row_groups": num_row_groups,
            "created_by": created_by,
            "format_version": format_version,
        });
        estimates.push(estimate_for_source(
            plugin.clone(),
            plugin,
            "parquet",
            rows,
            row_bytes,
            data_bytes,
            DEFAULT_STARTUP_MS,
            if rows_known { "observed" } else { "estimated" },
            metadata_json,
        ));
    }
    estimates
}

fn mount_kind(path: &Path) -> &'static str {
    let text = path_string(path);
    if text.contains("/forgejo") {
        "forgejo"
    } else if text.ends_with("/tools") {
        "git-cache"
    } else if text.ends_with("/git") {
        "git-mirror"
    } else {
        "directory"
    }
}

fn mount_entry_name(path: &Path) -> String {
    let text = path_string(path);
    if let Some(last) = path.file_name().and_then(|name| name.to_str()) {
        if last == "repos" && text.contains("forgejo") {
            return "forgejo".to_string();
        }
        if !last.is_empty() {
            return last.to_string();
        }
    }
    "mount".to_string()
}

fn mount_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_catalog_table(cfg)?;
    let dry_run = map
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let max_entries = map
        .get("max_entries")
        .or_else(|| map.get("scan_max_entries"))
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 10_000_000))
        .unwrap_or(cfg.scan_max_entries);
    let max_duration_ms = map
        .get("max_duration_ms")
        .or_else(|| map.get("scan_max_duration_ms"))
        .and_then(Value::as_u64)
        .map(|value| value.clamp(0, 300_000))
        .unwrap_or(cfg.scan_max_duration_ms);
    let input_paths = map.get("mounts").or_else(|| map.get("paths"));
    let explicit_mounts = input_paths.is_some();
    let mut specs: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    if let Some(value) = input_paths {
        if let Some(items) = value.as_array() {
            for item in items {
                if let Some(path) = item.as_str() {
                    specs.push((path.to_string(), None, None));
                } else if let Some(obj) = item.as_object() {
                    let path = obj
                        .get("path")
                        .or_else(|| obj.get("root"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if path.is_empty() {
                        continue;
                    }
                    let name = obj
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let kind = obj
                        .get("kind")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    specs.push((path, name, kind));
                }
            }
        }
    } else if !cfg.mount_paths.is_empty() {
        for path in &cfg.mount_paths {
            specs.push((path.clone(), None, None));
        }
    } else {
        for path in DEFAULT_MOUNT_ROOTS {
            specs.push((path.to_string(), None, None));
        }
    }
    if specs.is_empty() {
        return Err("mount requires at least one path".to_string());
    }

    let mut mount_estimates = Vec::new();
    let mut mount_summaries = Vec::new();
    let mut mount_parquet = Vec::new();
    let mut missing_mounts = Vec::new();
    let mut used_names = BTreeSet::new();
    for (raw, name_opt, kind_opt) in specs {
        let expanded = expand_tilde(&raw);
        if !expanded.exists() {
            if explicit_mounts {
                return Err(format!("mount path does not exist: {raw}"));
            }
            missing_mounts.push(raw);
            continue;
        }
        let scan = scan_mount(&expanded, max_entries, max_duration_ms)?;
        let kind = kind_opt.unwrap_or_else(|| mount_kind(&expanded).to_string());
        let mut name = name_opt.unwrap_or_else(|| mount_entry_name(&expanded));
        if !used_names.insert(name.clone()) {
            name = format!("{}-{:08x}", name, fnv1a64(&raw) as u32);
            used_names.insert(name.clone());
        }
        let resolved = fs::canonicalize(&expanded)
            .map(|path| path_string(&path))
            .unwrap_or_else(|_| path_string(&expanded));
        let rows = (scan.files + scan.symlinks).max(1);
        let data_bytes = scan.bytes.max(1);
        let row_bytes = data_bytes.div_ceil(rows).max(1);
        let metadata = json!({
            "source_type": "mount",
            "name": name,
            "path": raw,
            "resolved_path": resolved,
            "kind": kind,
            "files": scan.files,
            "dirs": scan.dirs,
            "symlinks": scan.symlinks,
            "entries": scan.entries,
            "bytes": scan.bytes,
            "git_dirs": scan.git_dirs,
            "parquet_files": scan.parquet.len(),
            "truncated": scan.truncated,
            "elapsed_ms": round4(scan.elapsed_ms),
        });
        mount_summaries.push(json!({
            "name": name,
            "path": raw,
            "resolved_path": resolved,
            "kind": kind,
            "rows": rows,
            "pages": ((data_bytes as f64 / DEFAULT_PAGE_SIZE).ceil() as u64).max(1),
            "bytes": scan.bytes,
            "files": scan.files,
            "dirs": scan.dirs,
            "symlinks": scan.symlinks,
            "git_dirs": scan.git_dirs,
            "parquet_files": scan.parquet.len(),
            "truncated": scan.truncated,
            "elapsed_ms": round4(scan.elapsed_ms),
        }));
        mount_parquet.extend(scan.parquet.iter().cloned());
        mount_estimates.push(estimate_for_source(
            format!("mount:{name}"),
            format!("mount:{}", path_string(&expanded)),
            "mount",
            rows,
            row_bytes,
            data_bytes,
            scan.elapsed_ms,
            "measured",
            metadata,
        ));
    }

    let (candidates, parquet_truncated) =
        collect_parquet_candidates(cfg, map, &mount_parquet);
    let parquet_dataset_count = candidates.iter().filter(|item| item.grouped).count();
    let parquet_file_entries = candidates.iter().filter(|item| !item.grouped).count();
    let parquet_files_total: u64 = candidates.iter().map(|item| item.files).sum();
    let mut sample_set = BTreeSet::new();
    for candidate in &candidates {
        for path in &candidate.sample_paths {
            if Path::new(path).is_file() {
                sample_set.insert(path.clone());
            }
        }
    }
    let sample_paths: Vec<String> = sample_set.into_iter().collect();
    let (parquet_meta, metadata_error) = match fetch_parquet_metadata(cfg, &sample_paths) {
        Ok(meta) => (meta, None),
        Err(error) => (BTreeMap::new(), Some(error)),
    };
    let parquet_estimates = build_parquet_estimates(
        candidates,
        &parquet_meta,
        metadata_error.as_deref(),
    );
    let mut all_estimates = mount_estimates;
    all_estimates.extend(parquet_estimates);

    let ddl = estimate_catalog_ddl(&cfg.catalog_table);
    if !dry_run {
        psql_exec(cfg, &ddl)?;
        for chunk in all_estimates.chunks(100) {
            let sql = estimate_upsert_sql(&cfg.catalog_table, chunk);
            psql_exec(cfg, &sql)?;
        }
        psql_exec(cfg, &format!("ANALYZE {};", cfg.catalog_table))?;
    }
    let limit = map
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 200) as usize)
        .unwrap_or(cfg.limit);
    let order = nonempty_str(map, "order").unwrap_or("pages");
    let include_unloaded = map
        .get("include_unloaded")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let catalog_sql = explain_catalog_sql(&cfg.catalog_table, order, limit, include_unloaded)?;
    let catalog_plan = if dry_run {
        Value::Null
    } else {
        let value = psql_json(cfg, &catalog_sql)?;
        let root = extract_plan_root(&value)?;
        plan_summary(&catalog_sql, root)
    };
    let tables: Vec<Value> = all_estimates
        .iter()
        .map(|estimate| {
            let mut value = estimate.to_json();
            value["metadata"] = estimate.metadata.clone();
            value
        })
        .collect();
    let total_rows: u64 = all_estimates.iter().map(|estimate| estimate.rows).sum();
    let total_pages: u64 = all_estimates.iter().map(|estimate| estimate.pages).sum();
    let total_data_bytes: u64 = all_estimates.iter().map(|estimate| estimate.data_bytes).sum();
    Ok(json!({
        "ok": true,
        "mode": "mount",
        "catalog_table": cfg.catalog_table,
        "dry_run": dry_run,
        "page_size": DEFAULT_PAGE_SIZE as u64,
        "mounts": mount_summaries,
        "missing_mounts": missing_mounts,
        "parquet": {
            "files": parquet_files_total,
            "datasets": parquet_dataset_count,
            "entries": parquet_file_entries,
            "truncated": parquet_truncated,
            "metadata_error": metadata_error,
        },
        "sources": all_estimates.len(),
        "total_rows": total_rows,
        "total_pages": total_pages,
        "total_data_bytes": total_data_bytes,
        "catalog_plan": catalog_plan,
        "tables": tables,
        "sql": {"create": ddl, "analyze": format!("ANALYZE {};", cfg.catalog_table)},
    }))
}

// ------------------------------------------------------ plocate / chroot inodes

#[derive(Clone, Debug)]
struct ChrootSpec {
    name: String,
    root: String,
    toplevel: Option<String>,
    deployed_at: Option<String>,
    installed: Option<u64>,
}

fn chroot_slug(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('_') {
            slug.push('_');
        }
    }
    let slug = slug.trim_matches('_').chars().take(40).collect::<String>();
    if slug.is_empty() {
        "root".to_string()
    } else {
        slug
    }
}

fn chroot_name_from_path(root: &Path) -> String {
    let mut name = root
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("root")
        .to_string();
    if name == "root" {
        name = root
            .parent()
            .and_then(|value| value.file_name())
            .and_then(|value| value.to_str())
            .unwrap_or("root")
            .to_string();
    }
    if name.is_empty() {
        "root".to_string()
    } else {
        name
    }
}

fn parse_chroot_specs(value: &Value) -> Vec<ChrootSpec> {
    let mut specs = Vec::new();
    let Some(items) = value.as_array() else {
        return specs;
    };
    for item in items {
        if let Some(raw) = item.as_str() {
            let root = expand_tilde(raw);
            let root_string = path_string(&root);
            specs.push(ChrootSpec {
                name: chroot_name_from_path(&root),
                root: root_string,
                toplevel: None,
                deployed_at: None,
                installed: None,
            });
        } else if let Some(obj) = item.as_object() {
            let raw = obj
                .get("root")
                .or_else(|| obj.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if raw.is_empty() {
                continue;
            }
            let root = expand_tilde(raw);
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| chroot_name_from_path(&root));
            specs.push(ChrootSpec {
                name,
                root: path_string(&root),
                toplevel: obj.get("toplevel").and_then(Value::as_str).map(str::to_string),
                deployed_at: obj
                    .get("deployed_at")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                installed: obj.get("installed").and_then(Value::as_u64),
            });
        }
    }
    specs
}

fn make_chroot_specs_unique(specs: Vec<ChrootSpec>) -> Vec<ChrootSpec> {
    let mut seen_roots = BTreeSet::new();
    let mut used_names = BTreeSet::new();
    let mut out = Vec::new();
    for mut spec in specs {
        if !seen_roots.insert(spec.root.clone()) {
            continue;
        }
        if !used_names.insert(spec.name.clone()) {
            let mut candidate = format!("{}-{:08x}", spec.name, fnv1a64(&spec.root) as u32);
            while !used_names.insert(candidate.clone()) {
                candidate.push('x');
            }
            spec.name = candidate;
        }
        out.push(spec);
    }
    out
}

fn discover_chroot_specs(
    cfg: &PluginConfig,
    map: &Map<String, Value>,
    allow_config_inode_roots: bool,
) -> Vec<ChrootSpec> {
    for key in ["chroot_roots", "inode_roots", "roots"] {
        if let Some(value) = map.get(key) {
            let specs = parse_chroot_specs(value);
            if !specs.is_empty() {
                return make_chroot_specs_unique(specs);
            }
        }
    }
    if !cfg.chroot_roots.is_empty() {
        let value = Value::Array(
            cfg.chroot_roots
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        );
        let specs = parse_chroot_specs(&value);
        if !specs.is_empty() {
            return make_chroot_specs_unique(specs);
        }
    }
    if allow_config_inode_roots && !cfg.inode_roots.is_empty() {
        let value = Value::Array(
            cfg.inode_roots
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        );
        let specs = parse_chroot_specs(&value);
        if !specs.is_empty() {
            return make_chroot_specs_unique(specs);
        }
    }
    let mut specs = Vec::new();
    let mut seen_roots = BTreeSet::new();
    let zos_bin = cfg
        .zos_bin
        .clone()
        .or_else(|| env::var("ZOS_BIN").ok().filter(|value| !value.trim().is_empty()))
        .unwrap_or_else(|| "zos".to_string());
    if let Ok(out) = Command::new(&zos_bin)
        .args(["chroot", "list", "--json"])
        .output()
    {
        if out.status.success() {
            if let Ok(value) = serde_json::from_slice::<Value>(&out.stdout) {
                if let Some(items) = value.get("roots").and_then(Value::as_array) {
                    for item in items {
                        let Some(root) = item.get("root").and_then(Value::as_str) else {
                            continue;
                        };
                        let root_path = expand_tilde(root);
                        let root_string = path_string(&root_path);
                        if !seen_roots.insert(root_string.clone()) {
                            continue;
                        }
                        specs.push(ChrootSpec {
                            name: item
                                .get("name")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| chroot_name_from_path(&root_path)),
                            root: root_string,
                            toplevel: item
                                .get("toplevel")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            deployed_at: item
                                .get("deployed_at")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            installed: item.get("installed").and_then(Value::as_u64),
                        });
                    }
                }
            }
        }
    }
    let base = expand_tilde(&cfg.chroot_dir);
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            let dir = entry.path();
            let root = dir.join("root");
            if !root.is_dir() {
                continue;
            }
            let root_string = path_string(&root);
            if !seen_roots.insert(root_string.clone()) {
                continue;
            }
            let toplevel = fs::read_to_string(dir.join("toplevel"))
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty());
            specs.push(ChrootSpec {
                name: entry.file_name().to_string_lossy().to_string(),
                root: root_string,
                toplevel,
                deployed_at: None,
                installed: None,
            });
        }
    }
    make_chroot_specs_unique(specs)
}

fn classify_chroot(path: &str, specs: &[ChrootSpec]) -> (String, String) {
    let mut best: Option<(&ChrootSpec, String, usize)> = None;
    for spec in specs {
        let root = spec.root.trim_end_matches('/');
        let rel = if path == root {
            Some("/".to_string())
        } else if let Some(rest) = path.strip_prefix(root).and_then(|v| v.strip_prefix('/')) {
            Some(rest.to_string())
        } else {
            None
        };
        if let Some(rel) = rel {
            let better = best
                .as_ref()
                .map(|(_, _, best_len)| root.len() > *best_len)
                .unwrap_or(true);
            if better {
                best = Some((spec, rel, root.len()));
            }
        }
    }
    match best {
        Some((spec, rel, _)) => (spec.name.clone(), rel),
        None => (String::new(), String::new()),
    }
}

fn csv_quote(value: &str) -> String {
    let value = value.replace('\0', "");
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn csv_line(fields: &[String]) -> String {
    let mut line = String::new();
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            line.push(',');
        }
        line.push_str(&csv_quote(field));
    }
    line.push('\n');
    line
}

fn nullable_sql(value: Option<&str>) -> String {
    value
        .map(sql_literal)
        .unwrap_or_else(|| "NULL".to_string())
}

fn temp_csv_path(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!(
        "zos-pgvector-{tag}-{}-{nanos}.csv",
        std::process::id()
    ))
}

fn plocate_table_ddl(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (\n  path text PRIMARY KEY,\n  dirname text NOT NULL DEFAULT '',\n  basename text NOT NULL DEFAULT '',\n  depth integer NOT NULL DEFAULT 0,\n  chroot text NOT NULL DEFAULT '',\n  rel_path text NOT NULL DEFAULT '',\n  source_db text NOT NULL DEFAULT '',\n  updated_at timestamptz NOT NULL DEFAULT now()\n);\n"
    )
}

fn chroot_table_ddl(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (\n  name text PRIMARY KEY,\n  root text NOT NULL,\n  slug text NOT NULL,\n  kind text NOT NULL DEFAULT 'chroot',\n  toplevel text,\n  deployed_at text,\n  installed bigint,\n  scanned_at timestamptz NOT NULL DEFAULT now()\n);\n"
    )
}

fn inode_table_ddl(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (\n  chroot text NOT NULL,\n  rel_path text NOT NULL,\n  path text NOT NULL,\n  inode bigint NOT NULL,\n  dev bigint NOT NULL,\n  mode bigint NOT NULL,\n  nlink bigint NOT NULL,\n  uid bigint NOT NULL,\n  gid bigint NOT NULL,\n  size bigint NOT NULL,\n  blocks bigint NOT NULL,\n  atime bigint NOT NULL,\n  mtime bigint NOT NULL,\n  ctime bigint NOT NULL,\n  kind text NOT NULL,\n  symlink_target text NOT NULL DEFAULT '',\n  depth integer NOT NULL DEFAULT 0,\n  root text NOT NULL,\n  scanned_at timestamptz NOT NULL DEFAULT now(),\n  PRIMARY KEY (chroot, rel_path)\n);\n"
    )
}

fn chroots_upsert_sql(table: &str, specs: &[ChrootSpec]) -> String {
    let mut sql = format!("TRUNCATE {table};\n");
    for spec in specs {
        let slug = chroot_slug(&spec.name);
        sql.push_str(&format!(
            "INSERT INTO {table} (name, root, slug, kind, toplevel, deployed_at, installed) VALUES ({}, {}, {}, 'chroot', {}, {}, {}) ON CONFLICT (name) DO UPDATE SET root = EXCLUDED.root, slug = EXCLUDED.slug, kind = EXCLUDED.kind, toplevel = EXCLUDED.toplevel, deployed_at = EXCLUDED.deployed_at, installed = EXCLUDED.installed, scanned_at = now();\n",
            sql_literal(&spec.name),
            sql_literal(&spec.root),
            sql_literal(&slug),
            nullable_sql(spec.toplevel.as_deref()),
            nullable_sql(spec.deployed_at.as_deref()),
            spec.installed.map(|v| v.to_string()).unwrap_or_else(|| "NULL".to_string()),
        ));
    }
    sql
}

fn plocate_views_sql(specs: &[ChrootSpec], plocate_table: &str) -> String {
    let mut sql = String::new();
    for spec in specs {
        let view = format!("zos_chroot_{}_paths", chroot_slug(&spec.name));
        sql.push_str(&format!(
            "CREATE OR REPLACE VIEW {view} AS SELECT rel_path, path, basename, dirname, depth, source_db, updated_at FROM {plocate_table} WHERE chroot = {};\n",
            sql_literal(&spec.name)
        ));
    }
    sql
}

fn inode_views_sql(specs: &[ChrootSpec], inode_table: &str) -> String {
    let mut sql = String::new();
    for spec in specs {
        let view = format!("zos_chroot_{}", chroot_slug(&spec.name));
        sql.push_str(&format!(
            "CREATE OR REPLACE VIEW {view} AS SELECT * FROM {inode_table} WHERE chroot = {};\n",
            sql_literal(&spec.name)
        ));
    }
    sql
}

fn register_catalog_estimates(
    cfg: &PluginConfig,
    estimates: &[PluginEstimate],
) -> Result<(), String> {
    if estimates.is_empty() {
        return Ok(());
    }
    validate_catalog_table(cfg)?;
    let ddl = format!("{NO_PARALLEL_SQL}{}", estimate_catalog_ddl(&cfg.catalog_table));
    psql_exec(cfg, &ddl)?;
    for chunk in estimates.chunks(100) {
        let sql = format!("{NO_PARALLEL_SQL}{}", estimate_upsert_sql(&cfg.catalog_table, chunk));
        psql_exec(cfg, &sql)?;
    }
    psql_exec(cfg, &format!("{NO_PARALLEL_SQL}ANALYZE {};", cfg.catalog_table))?;
    Ok(())
}

fn plocate_dbs_from(cfg: &PluginConfig, map: &Map<String, Value>) -> Vec<String> {
    if let Some(value) = map
        .get("plocate_dbs")
        .or_else(|| map.get("dbs"))
        .or_else(|| map.get("locate_dbs"))
    {
        let dbs = string_array(value);
        if !dbs.is_empty() {
            return dbs;
        }
    }
    if !cfg.plocate_dbs.is_empty() {
        return cfg.plocate_dbs.clone();
    }
    DEFAULT_PLOCATE_DBS.iter().map(|db| db.to_string()).collect()
}

fn load_plocate_db(
    cfg: &PluginConfig,
    db: &str,
    pattern: &str,
    specs: &[ChrootSpec],
    out_path: &Path,
) -> Result<(u64, u64, BTreeMap<String, u64>), String> {
    let bin = cfg
        .plocate_bin
        .clone()
        .or_else(|| env::var("PLOCATE_BIN").ok().filter(|value| !value.trim().is_empty()))
        .unwrap_or_else(|| "plocate".to_string());
    let mut child = Command::new(&bin)
        .args(["-d", db, "-0", "-r", pattern])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run {bin}: {e}"))?;
    let mut stderr = child.stderr.take();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "plocate produced no stdout".to_string())?;
    let file = fs::File::create(out_path)
        .map_err(|e| format!("could not create {}: {e}", path_string(out_path)))?;
    let mut writer = std::io::BufWriter::new(file);
    writer
        .write_all(b"path,dirname,basename,depth,chroot,rel_path,source_db\n")
        .map_err(|e| format!("could not write plocate csv: {e}"))?;
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    let mut rows = 0u64;
    let mut path_bytes = 0u64;
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    loop {
        buf.clear();
        let n = reader
            .read_until(0, &mut buf)
            .map_err(|e| format!("could not read plocate output: {e}"))?;
        if n == 0 {
            break;
        }
        if buf.last() == Some(&0) {
            buf.pop();
        }
        let path = String::from_utf8_lossy(&buf).replace('\0', "");
        if path.is_empty() {
            continue;
        }
        let path_obj = Path::new(&path);
        let dirname = path_obj
            .parent()
            .map(path_string)
            .unwrap_or_default();
        let basename = path_obj
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let depth = path.split('/').filter(|part| !part.is_empty()).count() as u64;
        let (chroot, rel_path) = classify_chroot(&path, specs);
        if !chroot.is_empty() {
            *counts.entry(chroot.clone()).or_insert(0) += 1;
        }
        path_bytes = path_bytes.saturating_add(path.len() as u64);
        let line = csv_line(&[
            path.clone(),
            dirname,
            basename,
            depth.to_string(),
            chroot,
            rel_path,
            db.to_string(),
        ]);
        writer
            .write_all(line.as_bytes())
            .map_err(|e| format!("could not write plocate csv: {e}"))?;
        rows += 1;
    }
    writer
        .flush()
        .map_err(|e| format!("could not flush plocate csv: {e}"))?;
    drop(writer);
    let status = child
        .wait()
        .map_err(|e| format!("could not wait for plocate: {e}"))?;
    let mut error_text = String::new();
    if let Some(mut handle) = stderr.take() {
        let _ = handle.read_to_string(&mut error_text);
    }
    if !status.success() {
        return Err(format!(
            "plocate failed for {db}: {}",
            error_text.trim()
        ));
    }
    Ok((rows, path_bytes, counts))
}

fn plocate_copy_sql(table: &str, file: &str) -> String {
    format!(
        "{NO_PARALLEL_SQL}BEGIN;\nCREATE TEMP TABLE plocate_stage (path text, dirname text, basename text, depth integer, chroot text, rel_path text, source_db text) ON COMMIT DROP;\n\\copy plocate_stage (path,dirname,basename,depth,chroot,rel_path,source_db) FROM {} WITH (FORMAT csv, HEADER true);\nINSERT INTO {table} (path,dirname,basename,depth,chroot,rel_path,source_db) SELECT path,dirname,basename,depth,chroot,rel_path,source_db FROM plocate_stage ON CONFLICT (path) DO NOTHING;\nCOMMIT;\n",
        sql_literal(file)
    )
}

fn plocate_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_ident(&cfg.plocate_table, "plocate_table")?;
    validate_ident(&cfg.chroot_table, "chroot_table")?;
    validate_catalog_table(cfg)?;
    let dry_run = map
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let truncate = map
        .get("truncate")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let pattern = nonempty_str(map, "plocate_pattern")
        .or_else(|| nonempty_str(map, "pattern"))
        .unwrap_or(&cfg.plocate_pattern)
        .to_string();
    let explicit_dbs = map.get("plocate_dbs").is_some()
        || map.get("dbs").is_some()
        || map.get("locate_dbs").is_some();
    let dbs = plocate_dbs_from(cfg, map);
    let specs = discover_chroot_specs(cfg, map, false);
    let mut db_summaries = Vec::new();
    let mut existing = Vec::new();
    for db in dbs {
        let expanded = expand_tilde(&db);
        if !expanded.exists() {
            if explicit_dbs {
                return Err(format!("plocate database does not exist: {db}"));
            }
            db_summaries.push(json!({"db": db, "ok": false, "error": "missing", "paths": 0}));
            continue;
        }
        existing.push(db);
    }
    if existing.is_empty() {
        return Err("no plocate databases found".to_string());
    }
    if !dry_run {
        let ddl = format!("{NO_PARALLEL_SQL}{}", plocate_table_ddl(&cfg.plocate_table));
        psql_exec(cfg, &ddl)?;
        if truncate {
            psql_exec(cfg, &format!("{NO_PARALLEL_SQL}TRUNCATE {};", cfg.plocate_table))?;
        }
    }
    let mut total_paths = 0u64;
    let mut total_path_bytes = 0u64;
    let mut chroot_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut total_elapsed_ms = 0.0f64;
    for db in &existing {
        let started = std::time::Instant::now();
        let temp = temp_csv_path("plocate");
        match load_plocate_db(cfg, db, &pattern, &specs, &temp) {
            Ok((rows, path_bytes, counts)) => {
                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                if !dry_run {
                    let copy_sql = plocate_copy_sql(&cfg.plocate_table, &path_string(&temp));
                    let load_result = psql_exec(cfg, &copy_sql);
                    let _ = fs::remove_file(&temp);
                    load_result?;
                } else {
                    let _ = fs::remove_file(&temp);
                }
                total_paths += rows;
                total_path_bytes += path_bytes;
                total_elapsed_ms += elapsed_ms;
                for (name, count) in counts {
                    *chroot_counts.entry(name).or_insert(0) += count;
                }
                db_summaries.push(json!({
                    "db": db,
                    "ok": true,
                    "paths": rows,
                    "path_bytes": path_bytes,
                    "elapsed_ms": round4(elapsed_ms),
                    "pattern": pattern,
                }));
            }
            Err(error) => {
                let _ = fs::remove_file(&temp);
                db_summaries.push(json!({
                    "db": db,
                    "ok": false,
                    "error": error,
                    "paths": 0,
                }));
            }
        }
    }
    let data_bytes = total_path_bytes.saturating_add(total_paths.saturating_mul(96)).max(1);
    let mut views = Vec::new();
    let mut chroots = Vec::new();
    for spec in &specs {
        let slug = chroot_slug(&spec.name);
        views.push(format!("zos_chroot_{slug}_paths"));
        chroots.push(json!({
            "name": spec.name,
            "root": spec.root,
            "slug": slug,
            "view": format!("zos_chroot_{slug}_paths"),
            "paths": chroot_counts.get(&spec.name).copied().unwrap_or(0),
            "toplevel": spec.toplevel,
            "deployed_at": spec.deployed_at,
            "installed": spec.installed,
        }));
    }
    if !dry_run {
        let index = format!("{}_chroot_idx", cfg.plocate_table)
            .chars()
            .take(63)
            .collect::<String>();
        psql_exec(
            cfg,
            &format!(
                "{NO_PARALLEL_SQL}CREATE INDEX IF NOT EXISTS {index} ON {} (chroot);\nANALYZE {};",
                cfg.plocate_table, cfg.plocate_table
            ),
        )?;
        let mut post = format!("{NO_PARALLEL_SQL}{}", chroot_table_ddl(&cfg.chroot_table));
        post.push_str(&chroots_upsert_sql(&cfg.chroot_table, &specs));
        post.push_str(&plocate_views_sql(&specs, &cfg.plocate_table));
        psql_exec(cfg, &post)?;
        let mut estimates = vec![estimate_for_source(
            "plocate:paths".to_string(),
            format!("plocate:{}", cfg.plocate_table),
            "plocate",
            total_paths,
            data_bytes.div_ceil(total_paths.max(1)).max(1),
            data_bytes,
            total_elapsed_ms,
            "measured",
            json!({
                "source_type": "plocate",
                "plocate_table": cfg.plocate_table,
                "chroot_table": cfg.chroot_table,
                "dbs": existing,
                "pattern": pattern,
            }),
        )];
        for spec in &specs {
            let rows = chroot_counts.get(&spec.name).copied().unwrap_or(0);
            let bytes = rows.saturating_mul(128).max(1);
            estimates.push(estimate_for_source(
                format!("plocate:{}", spec.name),
                format!("plocate:{}", spec.root),
                "plocate",
                rows,
                bytes.div_ceil(rows.max(1)).max(1),
                bytes,
                total_elapsed_ms,
                "measured",
                json!({
                    "source_type": "plocate_chroot",
                    "name": spec.name,
                    "root": spec.root,
                    "view": format!("zos_chroot_{}_paths", chroot_slug(&spec.name)),
                }),
            ));
        }
        register_catalog_estimates(cfg, &estimates)?;
    }
    Ok(json!({
        "ok": true,
        "mode": "plocate",
        "dry_run": dry_run,
        "plocate_table": cfg.plocate_table,
        "chroot_table": cfg.chroot_table,
        "dbs": db_summaries,
        "paths": total_paths,
        "data_bytes": data_bytes,
        "chroots": chroots,
        "views": views,
        "elapsed_ms": round4(total_elapsed_ms),
        "catalog_table": cfg.catalog_table,
    }))
}

#[derive(Clone, Debug, Default)]
struct InodeRootSummary {
    name: String,
    root: String,
    slug: String,
    view: String,
    entries: u64,
    files: u64,
    dirs: u64,
    symlinks: u64,
    bytes: u64,
    truncated: bool,
    elapsed_ms: f64,
}

fn inode_csv_line(
    spec: &ChrootSpec,
    rel_path: &str,
    path: &str,
    md: &fs::Metadata,
    kind: &str,
    symlink_target: &str,
    depth: usize,
) -> String {
    csv_line(&[
        spec.name.clone(),
        rel_path.to_string(),
        path.to_string(),
        md.ino().to_string(),
        md.dev().to_string(),
        md.mode().to_string(),
        md.nlink().to_string(),
        md.uid().to_string(),
        md.gid().to_string(),
        md.size().to_string(),
        md.blocks().to_string(),
        md.atime().to_string(),
        md.mtime().to_string(),
        md.ctime().to_string(),
        kind.to_string(),
        symlink_target.to_string(),
        depth.to_string(),
        spec.root.clone(),
    ])
}

fn scan_inode_root<W: Write>(
    spec: &ChrootSpec,
    writer: &mut W,
    rows_left: &mut u64,
    global_started: std::time::Instant,
    max_duration_ms: u64,
) -> Result<InodeRootSummary, String> {
    let root_path = expand_tilde(&spec.root);
    let root_md = fs::metadata(&root_path)
        .map_err(|e| format!("could not stat inode root {}: {e}", spec.root))?;
    if !root_md.is_dir() {
        return Err(format!("inode root is not a directory: {}", spec.root));
    }
    let root_dev = root_md.dev();
    let started = std::time::Instant::now();
    let mut summary = InodeRootSummary {
        name: spec.name.clone(),
        root: spec.root.clone(),
        slug: chroot_slug(&spec.name),
        view: format!("zos_chroot_{}", chroot_slug(&spec.name)),
        ..InodeRootSummary::default()
    };
    if *rows_left == 0 {
        summary.truncated = true;
        return Ok(summary);
    }
    let root_line = inode_csv_line(spec, "/", &spec.root, &root_md, "dir", "", 0);
    writer
        .write_all(root_line.as_bytes())
        .map_err(|e| format!("could not write inode csv: {e}"))?;
    *rows_left -= 1;
    summary.entries = 1;
    summary.dirs = 1;
    let mut stack = vec![(root_path, String::new(), 0usize)];
    while let Some((dir, rel_parent, depth)) = stack.pop() {
        if *rows_left == 0
            || global_started.elapsed().as_millis() as u64 >= max_duration_ms
        {
            summary.truncated = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if *rows_left == 0
                || global_started.elapsed().as_millis() as u64 >= max_duration_ms
            {
                summary.truncated = true;
                break;
            }
            let path = entry.path();
            let md = match fs::symlink_metadata(&path) {
                Ok(md) => md,
                Err(_) => continue,
            };
            let ft = md.file_type();
            let kind = if ft.is_symlink() {
                "symlink"
            } else if ft.is_dir() {
                "dir"
            } else if ft.is_file() {
                "file"
            } else {
                "other"
            };
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = if rel_parent.is_empty() {
                name
            } else {
                format!("{rel_parent}/{name}")
            };
            let child_depth = if rel_parent.is_empty() { 1 } else { depth + 1 };
            let target = if ft.is_symlink() {
                fs::read_link(&path)
                    .map(|value| path_string(&value))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let line = inode_csv_line(
                spec,
                &rel,
                &path_string(&path),
                &md,
                kind,
                &target,
                child_depth,
            );
            writer
                .write_all(line.as_bytes())
                .map_err(|e| format!("could not write inode csv: {e}"))?;
            *rows_left -= 1;
            summary.entries += 1;
            if ft.is_dir() {
                summary.dirs += 1;
                if md.dev() == root_dev {
                    stack.push((path, rel, child_depth));
                }
            } else if ft.is_symlink() {
                summary.symlinks += 1;
            } else if ft.is_file() {
                summary.files += 1;
                summary.bytes = summary.bytes.saturating_add(md.size());
            } else {
                summary.bytes = summary.bytes.saturating_add(md.size());
            }
        }
    }
    summary.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(summary)
}

fn inode_copy_sql(table: &str, file: &str) -> String {
    format!(
        "{NO_PARALLEL_SQL}BEGIN;\nTRUNCATE {table};\n\\copy {table} (chroot,rel_path,path,inode,dev,mode,nlink,uid,gid,size,blocks,atime,mtime,ctime,kind,symlink_target,depth,root) FROM {} WITH (FORMAT csv, HEADER true);\nCOMMIT;\n",
        sql_literal(file)
    )
}

fn inodes_operation(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_ident(&cfg.inode_table, "inode_table")?;
    validate_ident(&cfg.chroot_table, "chroot_table")?;
    validate_catalog_table(cfg)?;
    let dry_run = map
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let explicit_roots = map.get("roots").is_some()
        || map.get("inode_roots").is_some()
        || map.get("chroot_roots").is_some();
    let specs = discover_chroot_specs(cfg, map, true);
    if specs.is_empty() {
        return Err("no chroot roots found for inodes".to_string());
    }
    let max_entries = map
        .get("max_entries")
        .or_else(|| map.get("scan_max_entries"))
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 10_000_000))
        .unwrap_or(cfg.inode_max_entries);
    let max_duration_ms = map
        .get("max_duration_ms")
        .or_else(|| map.get("inode_max_duration_ms"))
        .and_then(Value::as_u64)
        .map(|value| value.clamp(0, 300_000))
        .unwrap_or(cfg.inode_max_duration_ms);
    let temp = temp_csv_path("inodes");
    let file = fs::File::create(&temp)
        .map_err(|e| format!("could not create {}: {e}", path_string(&temp)))?;
    let mut writer = std::io::BufWriter::new(file);
    writer
        .write_all(b"chroot,rel_path,path,inode,dev,mode,nlink,uid,gid,size,blocks,atime,mtime,ctime,kind,symlink_target,depth,root\n")
        .map_err(|e| format!("could not write inode csv: {e}"))?;
    let started = std::time::Instant::now();
    let mut rows_left = max_entries;
    let mut summaries = Vec::new();
    let mut root_errors = Vec::new();
    for spec in &specs {
        if rows_left == 0 {
            break;
        }
        match scan_inode_root(spec, &mut writer, &mut rows_left, started, max_duration_ms) {
            Ok(summary) => summaries.push(summary),
            Err(error) => {
                if explicit_roots {
                    let _ = fs::remove_file(&temp);
                    return Err(error);
                }
                root_errors.push(error);
            }
        }
    }
    writer
        .flush()
        .map_err(|e| format!("could not flush inode csv: {e}"))?;
    drop(writer);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let total_entries: u64 = summaries.iter().map(|item| item.entries).sum();
    let total_files: u64 = summaries.iter().map(|item| item.files).sum();
    let total_dirs: u64 = summaries.iter().map(|item| item.dirs).sum();
    let total_symlinks: u64 = summaries.iter().map(|item| item.symlinks).sum();
    let total_bytes: u64 = summaries.iter().map(|item| item.bytes).sum();
    let truncated = summaries.iter().any(|item| item.truncated) || rows_left == 0;
    let mut views = Vec::new();
    for summary in &summaries {
        views.push(summary.view.clone());
    }
    if !dry_run {
        let ddl = format!("{NO_PARALLEL_SQL}{}", inode_table_ddl(&cfg.inode_table));
        psql_exec(cfg, &ddl)?;
        let copy_sql = inode_copy_sql(&cfg.inode_table, &path_string(&temp));
        let load_result = psql_exec(cfg, &copy_sql);
        let _ = fs::remove_file(&temp);
        load_result?;
        let chroot_index = format!("{}_chroot_idx", cfg.inode_table)
            .chars()
            .take(63)
            .collect::<String>();
        let inode_index = format!("{}_inode_idx", cfg.inode_table)
            .chars()
            .take(63)
            .collect::<String>();
        psql_exec(
            cfg,
            &format!(
                "{NO_PARALLEL_SQL}CREATE INDEX IF NOT EXISTS {chroot_index} ON {} (chroot);\nCREATE INDEX IF NOT EXISTS {inode_index} ON {} (inode);\nANALYZE {};",
                cfg.inode_table, cfg.inode_table, cfg.inode_table
            ),
        )?;
        let mut post = format!("{NO_PARALLEL_SQL}{}", chroot_table_ddl(&cfg.chroot_table));
        post.push_str(&chroots_upsert_sql(&cfg.chroot_table, &specs));
        post.push_str(&inode_views_sql(&specs, &cfg.inode_table));
        psql_exec(cfg, &post)?;
        let data_bytes = total_entries.saturating_mul(256).saturating_add(total_bytes).max(1);
        let mut estimates = vec![estimate_for_source(
            "inodes:chroots".to_string(),
            format!("inodes:{}", cfg.inode_table),
            "inodes",
            total_entries,
            data_bytes.div_ceil(total_entries.max(1)).max(1),
            data_bytes,
            elapsed_ms,
            "measured",
            json!({
                "source_type": "inodes",
                "inode_table": cfg.inode_table,
                "chroot_table": cfg.chroot_table,
                "files": total_files,
                "dirs": total_dirs,
                "symlinks": total_symlinks,
                "truncated": truncated,
            }),
        )];
        for summary in &summaries {
            let row_bytes = summary
                .bytes
                .saturating_add(summary.entries.saturating_mul(256))
                .div_ceil(summary.entries.max(1))
                .max(1);
            let source_bytes = row_bytes.saturating_mul(summary.entries.max(1));
            estimates.push(estimate_for_source(
                format!("chroot:{}", summary.name),
                format!("chroot:{}", summary.root),
                "chroot",
                summary.entries,
                row_bytes,
                source_bytes,
                summary.elapsed_ms,
                "measured",
                json!({
                    "source_type": "chroot",
                    "name": summary.name,
                    "root": summary.root,
                    "view": summary.view,
                    "files": summary.files,
                    "dirs": summary.dirs,
                    "symlinks": summary.symlinks,
                    "bytes": summary.bytes,
                    "truncated": summary.truncated,
                }),
            ));
        }
        register_catalog_estimates(cfg, &estimates)?;
    } else {
        let _ = fs::remove_file(&temp);
    }
    let roots: Vec<Value> = summaries
        .iter()
        .map(|summary| {
            json!({
                "name": summary.name,
                "root": summary.root,
                "slug": summary.slug,
                "view": summary.view,
                "entries": summary.entries,
                "files": summary.files,
                "dirs": summary.dirs,
                "symlinks": summary.symlinks,
                "bytes": summary.bytes,
                "truncated": summary.truncated,
                "elapsed_ms": round4(summary.elapsed_ms),
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "mode": "inodes",
        "dry_run": dry_run,
        "inode_table": cfg.inode_table,
        "chroot_table": cfg.chroot_table,
        "entries": total_entries,
        "files": total_files,
        "dirs": total_dirs,
        "symlinks": total_symlinks,
        "bytes": total_bytes,
        "truncated": truncated,
        "elapsed_ms": round4(elapsed_ms),
        "roots": roots,
        "views": views,
        "errors": root_errors,
        "catalog_table": cfg.catalog_table,
    }))
}

fn operation_plan(cfg: &PluginConfig, map: &Map<String, Value>) -> Result<Value, String> {
    validate_table(cfg)?;
    let plugin_catalog = map
        .get("plugin_catalog")
        .or_else(|| map.get("catalog"))
        .or_else(|| map.get("plugin_tables"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = map
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 200) as usize)
        .unwrap_or(cfg.limit);
    let mut plan_mode = "search";
    let mut order: Option<String> = None;
    let mut include_unloaded: Option<bool> = None;
    let (sql, vector) = if plugin_catalog {
        validate_catalog_table(cfg)?;
        let order_value = nonempty_str(map, "order").unwrap_or("cost").to_string();
        let include = map
            .get("include_unloaded")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let sql = explain_catalog_sql(&cfg.catalog_table, &order_value, limit, include)?;
        plan_mode = "plugin_catalog";
        order = Some(order_value);
        include_unloaded = Some(include);
        (sql, None)
    } else if let Some(raw_sql) = nonempty_str(map, "sql") {
        let trimmed = raw_sql.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !(lower.starts_with("select") || lower.starts_with("with")) {
            return Err("plan sql must be a SELECT or WITH query".to_string());
        }
        plan_mode = "sql";
        (format!("EXPLAIN (FORMAT JSON) {trimmed};"), None)
    } else {
        let vector = search_vector(cfg, map)?;
        let min_score = map
            .get("min_score")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        (explain_sql(&cfg.table, &vector, limit, min_score), Some(vector))
    };
    let value = psql_json(cfg, &sql)?;
    let root = extract_plan_root(&value)?;
    let total_cost = root.get("Total Cost").and_then(Value::as_f64);
    let startup_cost = root.get("Startup Cost").and_then(Value::as_f64);
    let plan_rows = root.get("Plan Rows").and_then(Value::as_f64);
    let node_type = root.get("Node Type").and_then(Value::as_str);
    let mut result = json!({
        "ok": true,
        "table": cfg.table,
        "plan_mode": plan_mode,
        "sql": sql,
        "total_cost": total_cost,
        "startup_cost": startup_cost,
        "plan_rows": plan_rows,
        "node_type": node_type,
        "plan": root,
        "query_embedding": vector,
    });
    if plugin_catalog {
        result["catalog_table"] = json!(cfg.catalog_table);
        result["order"] = json!(order);
        result["include_unloaded"] = json!(include_unloaded);
    }
    Ok(result)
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
                "pipelight": "pipelight run repo-manager",
                "manifest": "deploy/zos-pgvector.manifest.json",
                "documentation": "docs/ZOS_PGVECTOR.md",
            },
        })),
        "tile" => Ok(json!({
            "ok": true,
            "tile": "pgvector",
            "title": "Postgres pgvector object search and query planner",
            "engine": "rust/zos-ffi",
            "actions": ["health", "init", "embed", "upsert", "search", "plan", "estimate", "mount", "plocate", "inodes", "introspect", "refresh", "realtime"],
            "defaults": {
                "table": DEFAULT_TABLE,
                "dim": DEFAULT_DIM,
                "index": DEFAULT_INDEX,
                "limit": DEFAULT_LIMIT,
                "catalog_table": DEFAULT_CATALOG_TABLE,
            },
        })),
        "config" => Ok(json!({
            "ok": true,
            "config": config_value(&call_config),
        })),
        "health" => operation_health(&call_config),
        "init" => operation_init(&call_config),
        "embed" => operation_embed(&call_config, &map),
        "upsert" => operation_upsert(&call_config, &map),
        "search" => operation_search(&call_config, &map),
        "plan" => operation_plan(&call_config, &map),
        "estimate" => estimate_operation(&call_config, &map),
        "mount" | "mounts" => mount_operation(&call_config, &map),
        "plocate" | "locate" => plocate_operation(&call_config, &map),
        "inodes" | "inode" => inodes_operation(&call_config, &map),
        "introspect" => introspect_operation(&call_config, &map),
        "refresh" => refresh_operation(&call_config, &map),
        "realtime" | "watch" => realtime_operation(&call_config, &map),
        other => Err(format!(
            "unknown operation '{other}' (expected one of: {})",
            OPERATIONS.join(", ")
        )),
    }
}

// ----------------------------------------------------------------------- FFI

const NAME_C: &[u8] = b"zos-pgvector\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-pgvector \xe2\x80\x94 Postgres/pgvector plugin: embed, init, upsert, vector search, EXPLAIN planner costs, and plugin table estimates\0";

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
    use std::path::PathBuf;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "zos-pgvector-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mock_psql(dir: &std::path::Path) -> PathBuf {
        let path = dir.join("psql");
        let script = r#"#!/bin/sh
sql=$(cat)
case "$sql" in
  *"pg_extension"*) printf '{"server_version":"14.25","pgvector_version":"0.7.0","vector_installed":true}\n' ;;
  *"INSERT INTO"*) printf 'a\nb\n' ;;
  *"jsonb_agg"*) printf '[{"id":"a","path":"src/lib.rs","kind":"rust","source":"template","score":0.9,"metadata":{}}]\n' ;;
  *"EXPLAIN"*) printf '[{"Plan":{"Node Type":"Seq Scan","Total Cost":12.5,"Startup Cost":0.0,"Plan Rows":10,"Plan Width":64}}]\n' ;;
  *) printf '' ;;
esac
"#;
        fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).unwrap();
        }
        path
    }

    #[test]
    fn about_config_redact_dsn_and_embedding_is_deterministic() {
        let _guard = TEST_LOCK.lock().unwrap();
        let cfg = build_config(
            r#"{"table":"zos_objects","dim":8,"index":"none","dsn":"postgres://user:secret@localhost/db"}"#,
        )
        .unwrap();
        let about = run(&cfg, "about", "{}").unwrap();
        assert_eq!(about["plugin"], NAME);
        let text = about.to_string();
        assert!(!text.contains("secret"), "{text}");
        for op in ["health", "init", "embed", "upsert", "search", "plan", "estimate", "mount", "plocate", "inodes", "introspect", "refresh", "realtime"] {
            assert!(about["operations"].as_array().unwrap().iter().any(|value| value == op));
        }
        let a = hash_embedding("alpha beta gamma", 8);
        let b = hash_embedding("alpha beta gamma", 8);
        let c = hash_embedding("something else", 8);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!((vector_norm(&a) - 1.0).abs() < 1e-9);
        let embedded = run(&cfg, "embed", r#"{"text":"alpha beta gamma"}"#).unwrap();
        assert_eq!(embedded["dim"], 8);
        assert_eq!(embedded["embedding"].as_array().unwrap().len(), 8);
        let dsn = redact_dsn("host=db password=topsecret user=u");
        assert!(!dsn.contains("topsecret"));
    }

    #[test]
    fn init_upsert_search_and_plan_use_pgvector_sql() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_dir("ops");
        let psql = mock_psql(&dir);
        let cfg = build_config(
            &json!({
                "psql": psql,
                "table": "zos_objects",
                "dim": 8,
                "index": "hnsw",
                "limit": 5,
            })
            .to_string(),
        )
        .unwrap();
        let health = run(&cfg, "health", "{}").unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["vector_installed"], true);
        let init = run(&cfg, "init", "{}").unwrap();
        assert_eq!(init["ok"], true);
        let sql = init["sql"].as_str().unwrap();
        assert!(sql.contains("CREATE EXTENSION IF NOT EXISTS vector"));
        assert!(sql.contains("embedding vector(8)"));
        assert!(sql.contains("USING hnsw"));
        let upsert = run(
            &cfg,
            "upsert",
            r#"{"objects":[{"id":"a","path":"src/lib.rs","content":"alpha beta"},{"id":"b","path":"src/main.rs","content":"gamma delta"}]}"#,
        )
        .unwrap();
        assert_eq!(upsert["ok"], true);
        assert_eq!(upsert["upserted"], 2);
        let search = run(&cfg, "search", r#"{"query":"alpha beta","limit":5}"#).unwrap();
        assert_eq!(search["ok"], true);
        assert_eq!(search["count"], 1);
        assert_eq!(search["results"][0]["id"], "a");
        assert!(search["sql"].as_str().unwrap().contains("<=>"));
        let plan = run(&cfg, "plan", r#"{"query":"alpha beta","limit":5}"#).unwrap();
        assert_eq!(plan["ok"], true);
        assert_eq!(plan["total_cost"], 12.5);
        assert_eq!(plan["plan_rows"], 10.0);
        assert_eq!(plan["node_type"], "Seq Scan");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn estimate_persists_plugin_table_pages_and_plans_catalog() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_dir("estimate");
        let psql = mock_psql_introspect(&dir);
        let zos = mock_zos(&dir);
        let cfg = build_config(
            &json!({
                "psql": psql,
                "zos": zos,
                "dim": 8,
                "table": "zos_objects",
                "catalog_table": "zos_plugin_tables",
            })
            .to_string(),
        )
        .unwrap();
        let dry = run(
            &cfg,
            "estimate",
            r#"{"dry_run":true,"overrides":{"alpha":{"rows":1000,"row_bytes":512,"latency_ms":2.5}}}"#,
        )
        .unwrap();
        assert_eq!(dry["ok"], true);
        assert_eq!(dry["plugins"], 3);
        assert_eq!(dry["tables"].as_array().unwrap().len(), 3);
        let alpha = dry["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|table| table["plugin"] == "alpha")
            .unwrap();
        assert_eq!(alpha["rows"], 1000);
        assert_eq!(alpha["row_bytes"], 512);
        assert_eq!(alpha["pages"], 63);
        assert_eq!(alpha["speed_source"], "observed");
        assert_eq!(alpha["latency_ms"], 2.5);
        assert!(alpha["total_cost"].as_f64().unwrap() > 0.0);
        assert!(dry["catalog_plan"].is_null());

        let probed = run(&cfg, "estimate", r#"{"dry_run":true,"probe":true}"#).unwrap();
        assert_eq!(probed["probed"], 2);
        assert_eq!(probed["measured"], 1);
        let alpha_probe = probed["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|table| table["plugin"] == "alpha")
            .unwrap();
        assert_eq!(alpha_probe["probe_ok"], true);
        assert_eq!(alpha_probe["speed_source"], "measured");
        assert_eq!(alpha_probe["operations"], json!(["about", "embed", "search"]));
        assert!(alpha_probe["probe_ms"].as_f64().unwrap() >= 0.0);
        let beta_probe = probed["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|table| table["plugin"] == "beta")
            .unwrap();
        assert_eq!(beta_probe["probe_ok"], false);
        assert!(beta_probe["probe_error"].as_str().unwrap().contains("beta has no about"));
        assert_eq!(beta_probe["speed_source"], "estimated");

        let live = run(&cfg, "estimate", r#"{"limit":5}"#).unwrap();
        assert_eq!(live["ok"], true);
        assert_eq!(live["catalog_table"], "zos_plugin_tables");
        assert_eq!(live["dry_run"], false);
        assert_eq!(live["catalog_plan"]["node_type"], "Seq Scan");
        assert!(live["catalog_plan"]["sql"]
            .as_str()
            .unwrap()
            .contains("FROM zos_plugin_tables"));

        let plan = run(&cfg, "plan", r#"{"plugin_catalog":true,"limit":5}"#).unwrap();
        assert_eq!(plan["ok"], true);
        assert_eq!(plan["plan_mode"], "plugin_catalog");
        assert_eq!(plan["catalog_table"], "zos_plugin_tables");
        assert_eq!(plan["node_type"], "Seq Scan");
        assert!(plan["sql"].as_str().unwrap().contains("FROM zos_plugin_tables"));

        let bad = build_config(&json!({"psql": psql, "zos": zos, "catalog_table": "bad;drop"}).to_string()).unwrap();
        let err = run(&bad, "estimate", r#"{"dry_run":true}"#).unwrap_err();
        assert!(err.contains("invalid catalog_table identifier"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mount_loads_local_roots_and_parquet_into_catalog() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_dir("mount");
        let root = dir.join("tools");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("a.txt"), b"hello").unwrap();
        fs::write(root.join("sub/b.bin"), b"0123456789").unwrap();
        let parquet = root.join("data.parquet");
        fs::write(&parquet, vec![7u8; 4096]).unwrap();
        let parquet_path = path_string(&parquet);
        let mock = dir.join("psql");
        let script = format!(
            r#"#!/bin/sh
sql=$(cat)
case "$sql" in
  *"file_metadata"*) printf '[{{"uri":"{}","num_rows":200,"num_row_groups":1,"created_by":"test","format_version":"2"}}]\n' ;;
  *"INSERT INTO"*) printf 'ok\n' ;;
  *"EXPLAIN"*) printf '[{{"Plan":{{"Node Type":"Seq Scan","Total Cost":12.5,"Startup Cost":0.0,"Plan Rows":2,"Plan Width":64}}}}]\n' ;;
  *) printf '' ;;
esac
"#,
            parquet_path.replace('\'', "''")
        );
        fs::write(&mock, script).unwrap();
        make_executable(&mock);
        let cfg = build_config(
            &json!({
                "psql": mock,
                "table": "zos_objects",
                "catalog_table": "zos_plugin_tables",
                "locate_parquet": false,
            })
            .to_string(),
        )
        .unwrap();
        let input = json!({
            "mounts": [{"path": root, "name": "tools", "kind": "git-cache"}],
            "parquet_paths": [parquet],
            "locate": false,
            "limit": 5,
        });
        let result = run(&cfg, "mount", &input.to_string()).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["mode"], "mount");
        assert_eq!(result["mounts"].as_array().unwrap().len(), 1);
        assert_eq!(result["mounts"][0]["name"], "tools");
        assert_eq!(result["mounts"][0]["kind"], "git-cache");
        assert_eq!(result["mounts"][0]["files"], 3);
        assert_eq!(result["mounts"][0]["dirs"], 2);
        assert_eq!(result["mounts"][0]["git_dirs"], 1);
        assert_eq!(result["mounts"][0]["bytes"], 4111);
        assert_eq!(result["sources"], 2);
        let tables = result["tables"].as_array().unwrap();
        let mount_table = tables.iter().find(|table| table["type"] == "mount").unwrap();
        assert_eq!(mount_table["plugin"], "mount:tools");
        assert_eq!(mount_table["rows"], 3);
        assert_eq!(mount_table["pages"], 1);
        assert_eq!(mount_table["speed_source"], "measured");
        assert_eq!(mount_table["metadata"]["source_type"], "mount");
        let parquet_table = tables.iter().find(|table| table["type"] == "parquet").unwrap();
        assert_eq!(parquet_table["plugin"], format!("parquet:{parquet_path}"));
        assert_eq!(parquet_table["rows"], 200);
        assert_eq!(parquet_table["data_bytes"], 4096);
        assert_eq!(parquet_table["row_bytes"], 21);
        assert_eq!(parquet_table["pages"], 1);
        assert_eq!(parquet_table["speed_source"], "observed");
        assert_eq!(parquet_table["metadata"]["metadata_backend"], "pg_parquet");
        assert_eq!(result["catalog_plan"]["node_type"], "Seq Scan");
        let plan = run(&cfg, "plan", r#"{"plugin_catalog":true,"limit":5}"#).unwrap();
        assert_eq!(plan["ok"], true);
        assert_eq!(plan["plan_mode"], "plugin_catalog");
        let dry = run(
            &cfg,
            "mount",
            &json!({"mounts": [root], "locate": false, "dry_run": true}).to_string(),
        )
        .unwrap();
        assert_eq!(dry["dry_run"], true);
        assert!(dry["catalog_plan"].is_null());
        let err = run(
            &cfg,
            "mount",
            &json!({"mounts": ["/no/such/path"], "locate": false}).to_string(),
        )
        .unwrap_err();
        assert!(err.contains("mount path does not exist"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn plocate_and_inodes_load_chroot_tables() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_dir("fsindex");
        let root = dir.join("chroot/demo/root");
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::write(root.join("etc/os-release"), b"ID=demo\n").unwrap();
        fs::write(root.join("MANIFEST.json"), b"{}").unwrap();
        let psql = mock_psql(&dir);
        let fake_db = dir.join("fake.db");
        fs::write(&fake_db, b"not a real db").unwrap();
        let locate = dir.join("plocate");
        let root_string = path_string(&root);
        let script = format!(
            "#!/bin/sh\nprintf '%s\\000%s\\000' '{}' '{}'\n",
            root_string.replace('\'', "'\\''"),
            format!("{root_string}/etc/os-release").replace('\'', "'\\''")
        );
        fs::write(&locate, script).unwrap();
        make_executable(&locate);
        let cfg = build_config(
            &json!({
                "psql": psql,
                "table": "zos_objects",
                "catalog_table": "zos_plugin_tables",
            })
            .to_string(),
        )
        .unwrap();
        let plocate = run(
            &cfg,
            "plocate",
            &json!({
                "plocate_dbs": [fake_db],
                "plocate_bin": locate,
                "chroot_roots": [root],
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(plocate["ok"], true);
        assert_eq!(plocate["mode"], "plocate");
        assert_eq!(plocate["paths"], 2);
        assert_eq!(plocate["chroots"][0]["name"], "demo");
        assert_eq!(plocate["chroots"][0]["paths"], 2);
        assert_eq!(plocate["views"], json!(["zos_chroot_demo_paths"]));
        assert_eq!(plocate["dbs"][0]["ok"], true);

        let inodes = run(
            &cfg,
            "inodes",
            &json!({
                "roots": [root],
                "max_entries": 1000,
                "max_duration_ms": 5000,
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(inodes["ok"], true);
        assert_eq!(inodes["mode"], "inodes");
        assert_eq!(inodes["roots"][0]["name"], "demo");
        assert_eq!(inodes["roots"][0]["view"], "zos_chroot_demo");
        assert!(inodes["entries"].as_u64().unwrap() >= 4);
        assert!(inodes["files"].as_u64().unwrap() >= 2);
        assert_eq!(inodes["truncated"], false);
        assert_eq!(inodes["views"], json!(["zos_chroot_demo"]));

        let dry = run(
            &cfg,
            "inodes",
            &json!({"roots": [root], "dry_run": true}).to_string(),
        )
        .unwrap();
        assert_eq!(dry["dry_run"], true);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn wrong_dimensions_bad_table_and_read_only_plan_sql_are_rejected() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_dir("errors");
        let psql = mock_psql(&dir);
        let cfg = build_config(&json!({"psql": psql, "dim": 8, "table": "zos_objects"}).to_string()).unwrap();
        let err = run(
            &cfg,
            "upsert",
            r#"{"id":"x","content":"alpha","embedding":[1,2,3]}"#,
        )
        .unwrap_err();
        assert!(err.contains("expected 8"), "{err}");
        let err = run(
            &cfg,
            "plan",
            r#"{"sql":"DELETE FROM zos_objects"}"#,
        )
        .unwrap_err();
        assert!(err.contains("SELECT or WITH"), "{err}");
        let bad = build_config(&json!({"psql": psql, "table": "bad;drop"}).to_string()).unwrap();
        let err = run(&bad, "init", "{}").unwrap_err();
        assert!(err.contains("invalid table identifier"), "{err}");
        let err = run(&cfg, "nope", "{}").unwrap_err();
        assert!(err.contains("unknown operation"));
        let _ = fs::remove_dir_all(dir);
    }

    fn make_executable(path: &std::path::Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        }
    }

    fn mock_zos(dir: &std::path::Path) -> PathBuf {
        let path = dir.join("zos");
        let script = r#"#!/bin/sh
case "$*" in
  *"plugin list --json"*) printf '{"plugins":[{"name":"alpha","version":"0.1.0","description":"Alpha host description"},{"name":"beta","version":"0.2.0","description":"Beta loaded plugin"}]}' ;;
  *"list --json"*) printf '[{"name":"alpha","version":"0.1.0","type":"ffi","binary":"/plugins/libalpha.so","binary_state":"ok","drivers":["zos"]},{"name":"gamma","version":"0.3.0","type":"tool","binary":"/plugins/gamma","binary_state":"missing","drivers":[]}]' ;;
  *"invoke alpha about"*) printf '{"ok":true,"operations":["about","embed","search"],"engine":"rust"}' ;;
  *"invoke beta about"*) printf '{"ok":false,"error":"beta has no about"}' ;;
  *) printf '' ;;
esac
"#;
        fs::write(&path, script).unwrap();
        make_executable(&path);
        path
    }

    fn mock_psql_introspect(dir: &std::path::Path) -> PathBuf {
        let path = dir.join("psql-introspect");
        let script = r#"#!/bin/sh
sql=$(cat)
case "$sql" in
  *"INSERT INTO"*) printf 'zos-plugin:alpha\nzos-plugin:beta\nzos-plugin:gamma\n' ;;
  *"jsonb_agg(jsonb_build_object"*) printf '[]\n' ;;
  *"jsonb_agg"*) printf '[]\n' ;;
  *"EXPLAIN"*) printf '[{"Plan":{"Node Type":"Seq Scan","Total Cost":12.5,"Startup Cost":0.0,"Plan Rows":3,"Plan Width":64}}]\n' ;;
  *"DELETE FROM"*) printf '' ;;
  *) printf '' ;;
esac
"#;
        fs::write(&path, script).unwrap();
        make_executable(&path);
        path
    }

    #[test]
    fn plugin_diff_classifies_new_updated_unchanged_and_removed() {
        let _guard = TEST_LOCK.lock().unwrap();
        let existing = BTreeMap::from([
            ("zos-plugin:alpha".to_string(), "old".to_string()),
            ("zos-plugin:beta".to_string(), "same".to_string()),
            ("zos-plugin:old".to_string(), "x".to_string()),
        ]);
        let current: Vec<Map<String, Value>> = vec![
            json!({"id":"zos-plugin:alpha","metadata":{"fingerprint":"new"}}).as_object().unwrap().clone(),
            json!({"id":"zos-plugin:beta","metadata":{"fingerprint":"same"}}).as_object().unwrap().clone(),
            json!({"id":"zos-plugin:gamma","metadata":{"fingerprint":"new"}}).as_object().unwrap().clone(),
        ];
        let diff = diff_plugin_objects(&existing, &current);
        assert_eq!(diff.new_ids, vec!["zos-plugin:gamma"]);
        assert_eq!(diff.updated_ids, vec!["zos-plugin:alpha"]);
        assert_eq!(diff.unchanged_ids, vec!["zos-plugin:beta"]);
        assert_eq!(diff.removed_ids, vec!["zos-plugin:old"]);
    }

    #[test]
    fn introspect_and_realtime_load_zos_plugins_into_pgvector() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_dir("introspect");
        let psql = mock_psql_introspect(&dir);
        let zos = mock_zos(&dir);
        let cfg = build_config(
            &json!({"psql": psql, "zos": zos, "dim": 8, "table": "zos_objects"}).to_string(),
        )
        .unwrap();
        let introspect = run(&cfg, "introspect", "{}").unwrap();
        assert_eq!(introspect["ok"], true);
        assert_eq!(introspect["plugins"], 3);
        assert_eq!(introspect["registered"], 2);
        assert_eq!(introspect["loaded"], 2);
        assert_eq!(introspect["upserted"], 3);
        assert_eq!(introspect["plugin_names"], json!(["alpha", "beta", "gamma"]));

        let dry = run(&cfg, "introspect", r#"{"dry_run":true}"#).unwrap();
        let objects = dry["objects"].as_array().unwrap();
        assert_eq!(objects.len(), 3);
        let alpha = objects.iter().find(|obj| obj["id"] == "zos-plugin:alpha").unwrap();
        assert_eq!(alpha["kind"], "zos-plugin");
        assert_eq!(alpha["metadata"]["loaded"], true);
        assert_eq!(alpha["metadata"]["type"], "ffi");
        assert_eq!(alpha["metadata"]["drivers"], json!(["zos"]));
        assert!(alpha["content"].as_str().unwrap().contains("Alpha host description"));
        let gamma = objects.iter().find(|obj| obj["id"] == "zos-plugin:gamma").unwrap();
        assert_eq!(gamma["metadata"]["loaded"], false);
        assert_eq!(gamma["metadata"]["source"], "zos-registry");

        let refresh = run(&cfg, "refresh", "{}").unwrap();
        assert_eq!(refresh["ok"], true);
        assert_eq!(refresh["new"], json!(["alpha", "beta", "gamma"]));
        assert_eq!(refresh["updated"], json!([]));
        assert_eq!(refresh["upserted"], 3);
        let realtime = run(&cfg, "realtime", r#"{"polls":2,"interval_ms":0}"#).unwrap();
        assert_eq!(realtime["ok"], true);
        assert_eq!(realtime["calls"], 2);
        assert_eq!(realtime["total_new"], 6);
        assert_eq!(realtime["events"].as_array().unwrap().len(), 6);
        assert_eq!(realtime["snapshots"].as_array().unwrap().len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn psql_failure_is_surfaced() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_dir("fail");
        let psql = dir.join("psql");
        fs::write(&psql, "#!/bin/sh\necho 'connection refused' >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&psql).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&psql, perms).unwrap();
        }
        let cfg = build_config(&json!({"psql": psql}).to_string()).unwrap();
        let err = run(&cfg, "health", "{}").unwrap_err();
        assert!(err.contains("psql failed") && err.contains("connection refused"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }
}
