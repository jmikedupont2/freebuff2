//! Rust disk-usage tile + ZOS FFI plugin + WASM core.
//!
//! The native build queries Postgres (`zos_inodes`, `zos_chroots`,
//! `zos_plocate_paths`, `zos_plugin_tables`) through `psql`. The same rendering
//! and reporting code compiles to `wasm32-unknown-unknown`, where it renders a
//! data snapshot supplied by the Cloudflare Worker or the static browser client.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

pub const NAME: &str = "zos-disk-usage";
pub const VERSION: &str = "0.1.0";
pub const DESCRIPTION: &str = "zos-disk-usage — disk usage tile over Postgres zos_inodes: native ZOS FFI plugin, Worker wasm server, and Cloudflare static wasm client";
pub const OPERATIONS: &[&str] = &[
    "status",
    "about",
    "tile",
    "config",
    "data",
    "snapshot",
    "render",
    "response",
    "reports",
    "share",
    "join",
    "read",
    "fetch",
    "invite",
];

const CACHE_TTL_SECONDS: f64 = 30.0;
const NO_PARALLEL_SQL: &str =
    "SET max_parallel_workers_per_gather = 0; SET max_parallel_workers = 0; ";

const SQL_CHROOTS: &str = r#"
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT i.chroot,
         coalesce(c.slug, '') AS slug,
         coalesce(c.root, '') AS root,
         count(*) AS entries,
         count(*) FILTER (WHERE i.kind = 'file') AS files,
         count(*) FILTER (WHERE i.kind = 'dir') AS dirs,
         count(*) FILTER (WHERE i.kind = 'symlink') AS symlinks,
         coalesce(sum(i.size) FILTER (WHERE i.kind = 'file'), 0)::bigint AS bytes
  FROM zos_inodes i
  LEFT JOIN zos_chroots c ON c.name = i.chroot
  GROUP BY i.chroot, c.slug, c.root
  ORDER BY bytes DESC, entries DESC
) t;
"#;

const SQL_REPOS: &str = r#"
WITH g AS (
  SELECT chroot, size, kind,
         CASE
           WHEN rel_path ~ '/\.git(/|$)' THEN regexp_replace(rel_path, '/\.git(/.*)?$', '')
           WHEN rel_path ~ '\.git/objects(/|$)' THEN regexp_replace(rel_path, '/objects(/.*)?$', '')
           ELSE regexp_replace(rel_path, '\.git$', '')
         END AS repo
  FROM zos_inodes
  WHERE (rel_path ~ '/\.git(/|$)' OR rel_path ~ '\.git/objects(/|$)' OR rel_path ~ '\.git$')
    AND rel_path !~ '(^|/)(target|node_modules)/'
)
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot, repo,
         count(*) FILTER (WHERE kind = 'file')::bigint AS files,
         coalesce(sum(size) FILTER (WHERE kind = 'file'), 0)::bigint AS bytes
  FROM g
  GROUP BY chroot, repo
  HAVING coalesce(sum(size) FILTER (WHERE kind = 'file'), 0) > 0
  ORDER BY bytes DESC
  LIMIT 80
) t;
"#;

const SQL_CODE: &str = r#"
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot,
         regexp_replace(rel_path, '/[^/]+$', '') AS dir,
         count(*)::bigint AS files,
         sum(size)::bigint AS bytes
  FROM zos_inodes
  WHERE kind = 'file'
    AND rel_path ~* '\.(rs|py|nix|js|jsx|ts|tsx|c|h|cc|cpp|go|java|lean|sh)$'
    AND rel_path !~* '(^|/)(node_modules|target|\.git)/'
  GROUP BY chroot, dir
  ORDER BY bytes DESC
  LIMIT 60
) t;
"#;

const SQL_CHATS: &str = r#"
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot, rel_path, kind, size
  FROM zos_inodes
  WHERE (rel_path ~* '(^|/)(chat|chats|pastebin|paste|spool|relay|rooms?|posts?)(/|$)'
         OR rel_path ILIKE '%kant-pastebin%')
    AND rel_path !~* '(^|/)(node_modules|target|\.git)/'
  ORDER BY size DESC
  LIMIT 80
) t;
"#;

const SQL_DOC_CANDIDATES: &str = r#"
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot, root, rel_path, size
  FROM zos_inodes
  WHERE kind = 'file'
    AND size BETWEEN 32 AND 262144
    AND (rel_path ~* '(^|/)(readme|readme\..*|index\.html|urls?\.(json|txt)|links?\.(json|txt)|docs?\.(md|html|txt))$'
         OR rel_path ~* '\.(md|mdx|html)$')
    AND rel_path !~* '(^|/)(node_modules|target|\.git|site-packages|vendor|dist|build)/'
  ORDER BY size DESC
  LIMIT 60
) t;
"#;

const SQL_COUNTS: &str = r#"
SELECT json_build_object(
  'plocate_paths', (SELECT count(*) FROM zos_plocate_paths),
  'inode_pages', (SELECT coalesce(max(estimated_pages), 0) FROM zos_plugin_tables WHERE type = 'inodes')
);
"#;

const SQL_TREES: &str = r#"
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot,
         concat_ws('/', nullif(split_part(rel_path, '/', 1), ''),
                        nullif(split_part(rel_path, '/', 2), ''),
                        nullif(split_part(rel_path, '/', 3), '')) AS tree,
         count(*)::bigint AS files,
         sum(size)::bigint AS bytes
  FROM zos_inodes
  WHERE kind = 'file'
  GROUP BY chroot, tree
  ORDER BY bytes DESC
  LIMIT 30
) t;
"#;

const SQL_EXTENSIONS: &str = r#"
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT lower(substring(rel_path from '\.([A-Za-z0-9]+)$')) AS ext,
         count(*)::bigint AS files,
         sum(size)::bigint AS bytes
  FROM zos_inodes
  WHERE kind = 'file'
    AND rel_path ~* '\.(rs|py|nix|js|jsx|ts|tsx|c|h|cc|cpp|go|java|lean|sh|md|json|toml|yml|yaml|lock|txt|html|css)$'
    AND rel_path !~* '(^|/)(node_modules|target|\.git)/'
  GROUP BY 1
  ORDER BY bytes DESC
  LIMIT 25
) t;
"#;

// ---------------------------------------------------------------- helpers

pub fn html_esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

fn value_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
    }
}

fn jstr<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn ju64(value: &Value, key: &str) -> u64 {
    match value.get(key) {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_i64().map(|v| v.max(0) as u64))
            .or_else(|| n.as_f64().map(|f| f.max(0.0) as u64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

fn jarr<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub fn human_bytes(n: u64) -> String {
    let mut value = n as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if value.abs() < 1024.0 || unit == "TB" {
            if unit == "B" {
                return format!("{} B", value as u64);
            }
            return format!("{:.1} {}", value, unit);
        }
        value /= 1024.0;
    }
    format!("{} B", n)
}

pub fn compact(value: &str, limit: usize) -> String {
    let count = value.chars().count();
    if count <= limit {
        return value.to_string();
    }
    let keep = limit.saturating_sub(1);
    let mut out: String = value.chars().take(keep).collect();
    out.push('…');
    out
}

pub fn pct_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &b in value.as_bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/');
        if safe {
            out.push(b as char);
        } else {
            let _ = write!(&mut out, "%{:02X}", b);
        }
    }
    out
}

pub fn clean_url(url: &str) -> &str {
    url.trim_end_matches(|c| matches!(c, '.' | ',' | ';' | ':'))
}

pub fn extract_urls(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let scheme_len = if rest.starts_with(b"https://") {
            8
        } else if rest.starts_with(b"http://") {
            7
        } else {
            i += 1;
            continue;
        };
        let mut end = i + scheme_len;
        while end < bytes.len() {
            let b = bytes[end];
            if b.is_ascii_whitespace() || matches!(b, b'<' | b'>' | b'"' | b'\'' | b')' | b']' | b'}') {
                break;
            }
            end += 1;
        }
        let candidate = String::from_utf8_lossy(&bytes[i..end]);
        let url = clean_url(&candidate);
        if url.len() > scheme_len && seen.insert(url.to_string()) {
            out.push(url.to_string());
        }
        i = end.max(i + 1);
    }
    out
}

pub fn github_url(repo: &str) -> Option<String> {
    let repo = repo.trim_end_matches('/');
    if let Some(idx) = repo.rfind("github.com/") {
        let rest = &repo[idx + "github.com/".len()..];
        let mut parts = rest.splitn(2, '/');
        let owner = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("").trim_end_matches(".git");
        if !owner.is_empty() && !name.is_empty() && !name.contains('/') {
            return Some(format!("https://github.com/{owner}/{name}"));
        }
    }
    if let Some(idx) = repo.rfind("github_com__") {
        let rest = &repo[idx + "github_com__".len()..];
        let mut parts = rest.splitn(2, "__");
        let owner = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("").trim_end_matches(".git");
        if !owner.is_empty() && !name.is_empty() && !name.contains('/') {
            return Some(format!("https://github.com/{owner}/{name}"));
        }
    }
    None
}

pub fn repo_label(repo: &str) -> String {
    let repo = repo.trim_end_matches('/');
    if repo.is_empty() {
        return "—".to_string();
    }
    repo.rsplit('/').next().unwrap_or(repo).to_string()
}

fn format_epoch(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", y, m, d, hour, minute)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn timestamp_for(data: &Value) -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = data;
        format_epoch(now_secs())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let from_data = jstr(data, "generated_at");
        if from_data.is_empty() {
            "1970-01-01 00:00 UTC".to_string()
        } else {
            from_data.to_string()
        }
    }
}

// ------------------------------------------------------------- native data

#[cfg(not(target_arch = "wasm32"))]
mod live {
    use super::*;
    use std::process::Command;

    fn current_user() -> String {
        if let Ok(user) = std::env::var("USER") {
            if !user.trim().is_empty() {
                return user;
            }
        }
        Command::new("id")
            .arg("-un")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "postgres".to_string())
    }

    fn dsn() -> String {
        if let Ok(v) = std::env::var("PGVECTOR_DSN") {
            if !v.trim().is_empty() {
                return v;
            }
        }
        if let Ok(v) = std::env::var("DATABASE_URL") {
            if !v.trim().is_empty() {
                return v;
            }
        }
        format!("dbname=pgvector_example user={}", current_user())
    }

    fn find_psql() -> String {
        let psql = std::env::var("PSQL").unwrap_or_else(|_| "psql".to_string());
        if psql.contains('/') {
            return psql;
        }
        if let Ok(paths) = std::env::var("PATH") {
            for dir in paths.split(':') {
                let candidate = PathBuf::from(dir).join(&psql);
                if candidate.is_file() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
        }
        psql
    }

    pub fn psql_json(sql: &str) -> Result<Value, String> {
        let psql = find_psql();
        let output = Command::new(&psql)
            .args([
                "-w",
                "-X",
                "-q",
                "-At",
                "-v",
                "ON_ERROR_STOP=1",
                &format!("--dbname={}", dsn()),
                "-c",
                &format!("{NO_PARALLEL_SQL}{sql}"),
            ])
            .output()
            .map_err(|e| format!("psql executable not found or failed to start: {psql}: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = if stderr.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                stderr.trim().to_string()
            };
            let code = output.status.code().unwrap_or(-1);
            return Err(format!(
                "psql failed ({code}): {}",
                detail.chars().take(500).collect::<String>()
            ));
        }
        let out = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if out.is_empty() {
            return Ok(json!([]));
        }
        serde_json::from_str(&out).map_err(|e| {
            format!(
                "psql returned invalid JSON: {} ({e})",
                out.chars().take(300).collect::<String>()
            )
        })
    }

    fn uid() -> u32 {
        Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    fn cache_path() -> PathBuf {
        if let Ok(path) = std::env::var("ZOS_DISK_USAGE_CACHE") {
            if !path.trim().is_empty() {
                return PathBuf::from(path);
            }
        }
        PathBuf::from(format!("/tmp/disk-usage-tile-data-{}.json", uid()))
    }

    fn home_dir() -> PathBuf {
        std::env::var("HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/home/mdupont"))
    }

    fn push_glob(dir: &Path, wanted: &str, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if wanted == "*/*" {
                if path.is_dir() {
                    let readme = path.join("README.md");
                    if readme.is_file() {
                        out.push(readme);
                    }
                }
            } else if wanted == "*.md" {
                if path.is_file()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.ends_with(".md"))
                        .unwrap_or(false)
                {
                    out.push(path);
                }
            }
        }
    }

    fn host_doc_paths() -> Vec<PathBuf> {
        let home = home_dir();
        let mut paths = Vec::new();
        push_glob(&home.join("projects"), "*/*", &mut paths);
        push_glob(&home.join("projects/freebuff2/docs"), "*.md", &mut paths);
        push_glob(&home.join("DOCS"), "*.md", &mut paths);
        paths.sort();
        paths.dedup();
        paths.truncate(120);
        paths
    }

    pub fn load_urls(repos: &[Value]) -> Vec<Value> {
        let mut items = Vec::new();
        let mut seen_urls = std::collections::BTreeSet::new();
        let mut sources: Vec<(String, String, String, u64, String, String)> = Vec::new();

        for path in host_doc_paths() {
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > 262_144 {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let label = path.to_string_lossy().into_owned();
            sources.push((label.clone(), String::new(), label, meta.len(), String::new(), text));
        }

        if let Ok(candidates) = psql_json(SQL_DOC_CANDIDATES) {
            if let Some(rows) = candidates.as_array() {
                for row in rows {
                    let root = jstr(row, "root");
                    let rel = jstr(row, "rel_path");
                    let full = PathBuf::from(root.trim_end_matches('/'))
                        .join(rel.trim_start_matches('/'));
                    let Ok(meta) = std::fs::metadata(&full) else {
                        continue;
                    };
                    if !meta.is_file() || meta.len() > 262_144 {
                        continue;
                    }
                    let Ok(bytes) = std::fs::read(&full) else {
                        continue;
                    };
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let mut related = String::new();
                    for r in repos {
                        let rp = jstr(r, "repo");
                        if !rp.is_empty()
                            && (rel == rp || rel.starts_with(&format!("{}/", rp.trim_end_matches('/'))))
                        {
                            related = repo_label(rp);
                            break;
                        }
                    }
                    sources.push((
                        full.to_string_lossy().into_owned(),
                        jstr(row, "chroot").to_string(),
                        rel.to_string(),
                        meta.len(),
                        related,
                        text,
                    ));
                }
            }
        }

        for (label, chroot, rel_path, size, repo, text) in sources {
            for url in extract_urls(&text) {
                if !seen_urls.insert(url.clone()) {
                    continue;
                }
                items.push(json!({
                    "url": url,
                    "source": label,
                    "rel_path": rel_path,
                    "chroot": chroot,
                    "size": size,
                    "repo": repo,
                }));
                if items.len() >= 80 {
                    return items;
                }
            }
        }
        items
    }

    pub fn load_live_data(force: bool) -> Result<Value, String> {
        let cache = cache_path();
        let now = now_secs() as f64;
        if !force {
            if let Ok(text) = std::fs::read_to_string(&cache) {
                if let Ok(cached) = serde_json::from_str::<Value>(&text) {
                    let at = cached.get("at").and_then(Value::as_f64).unwrap_or(0.0);
                    if now - at < CACHE_TTL_SECONDS {
                        if let Some(data) = cached.get("data") {
                            return Ok(data.clone());
                        }
                    }
                }
            }
        }

        let chroots = psql_json(SQL_CHROOTS)?;
        let repos = psql_json(SQL_REPOS)?;
        let code = psql_json(SQL_CODE)?;
        let chats = psql_json(SQL_CHATS)?;
        let counts_value = psql_json(SQL_COUNTS)?;
        let counts = if let Some(arr) = counts_value.as_array() {
            arr.first().cloned().unwrap_or_else(|| json!({}))
        } else if counts_value.is_object() {
            counts_value
        } else {
            json!({})
        };
        let repo_rows = repos.as_array().cloned().unwrap_or_default();
        let urls = load_urls(&repo_rows);
        let trees = psql_json(SQL_TREES).unwrap_or_else(|_| json!([]));
        let exts = psql_json(SQL_EXTENSIONS).unwrap_or_else(|_| json!([]));
        let data = json!({
            "chroots": chroots,
            "repos": repos,
            "code": code,
            "chats": chats,
            "counts": counts,
            "urls": urls,
            "trees": trees,
            "exts": exts,
            "generated_at": format_epoch(now as u64),
        });
        let record = json!({"at": now, "data": data});
        if let Some(parent) = cache.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = cache.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&tmp, record.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &cache);
        }
        Ok(data)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use live::load_live_data;

#[cfg(target_arch = "wasm32")]
pub fn load_live_data(_force: bool) -> Result<Value, String> {
    Err("wasm has no Postgres access; pass a data snapshot".to_string())
}

// --------------------------------------------------------------- rendering

fn badge(text: &str) -> String {
    format!(r#"<span class="badge">{}</span>"#, html_esc(text))
}

fn table_html(section: &str, headers: &[&str], body: &str, numeric: &[&str]) -> String {
    let mut heads = String::new();
    for h in headers {
        let cls = if numeric.contains(h) { r#" class="num""# } else { "" };
        let _ = write!(&mut heads, "<th{cls}>{h}</th>");
    }
    let body = if body.is_empty() {
        format!(
            r#"<tr><td class="dim" colspan="{}">no rows</td></tr>"#,
            headers.len()
        )
    } else {
        body.to_string()
    };
    format!(
        r#"<table data-section-table="{section}"><thead><tr>{heads}</tr></thead><tbody>{body}</tbody></table>"#
    )
}

pub fn render_page(data: &Value, q: &str, tab: &str) -> String {
    let chroots = jarr(data, "chroots");
    let repos = jarr(data, "repos");
    let code = jarr(data, "code");
    let chats = jarr(data, "chats");
    let urls = jarr(data, "urls");
    let counts = data.get("counts").cloned().unwrap_or_else(|| json!({}));

    let total_entries: u64 = chroots.iter().map(|r| ju64(r, "entries")).sum();
    let total_bytes: u64 = chroots.iter().map(|r| ju64(r, "bytes")).sum();
    let total_files: u64 = chroots.iter().map(|r| ju64(r, "files")).sum();
    let max_bytes = chroots
        .iter()
        .map(|r| ju64(r, "bytes"))
        .max()
        .unwrap_or(0)
        .max(1);
    let plocate_paths = ju64(&counts, "plocate_paths");
    let now = timestamp_for(data);

    let tabs = [
        ("all", "All"),
        ("projects", "Projects"),
        ("chroots", "Chroots"),
        ("code", "Code"),
        ("chats", "Chats / posts"),
        ("urls", "URLs / docs"),
    ];
    let mut nav = String::new();
    for (key, label) in tabs {
        let pressed = if key == tab { "true" } else { "false" };
        let _ = write!(
            &mut nav,
            r#"<button class="tab" data-tab="{key}" aria-pressed="{pressed}">{label}</button>"#
        );
    }

    // Projects table
    let max_project_bytes = repos
        .iter()
        .take(20)
        .map(|r| ju64(r, "bytes"))
        .max()
        .unwrap_or(0)
        .max(1);
    let mut project_rows = String::new();
    for r in repos {
        let repo = jstr(r, "repo");
        let chroot = jstr(r, "chroot");
        let gh = github_url(repo);
        let label = repo_label(repo);
        let link = match &gh {
            Some(url) => format!(
                r#"<a href="{}" target="_blank" rel="noopener noreferrer">{}</a>"#,
                html_esc(url),
                html_esc(&label)
            ),
            None => format!(r#"<span class="mono">{}</span>"#, html_esc(&label)),
        };
        let bytes = ju64(r, "bytes");
        let pct = 100.0 * bytes as f64 / max_project_bytes as f64;
        let search = format!(
            "{} {} {}",
            repo,
            chroot,
            gh.as_deref().unwrap_or("")
        );
        let _ = write!(
            &mut project_rows,
            r#"<tr class="row" data-section="projects" data-search="{}"><td>{}<div class="subpath">{}</div></td><td>{}</td><td class="num">{}</td><td class="num">{}<div class="bar"><span style="width:{:.1}%"></span></div></td><td><a href="/tile/plocate?q={}">search</a></td></tr>"#,
            html_esc(&search),
            link,
            html_esc(&compact(repo, 150)),
            html_esc(chroot),
            ju64(r, "files"),
            human_bytes(bytes),
            pct,
            pct_encode(&repo_label(repo)),
        );
    }

    let mut chroot_rows = String::new();
    for r in chroots {
        let chroot = jstr(r, "chroot");
        let slug = jstr(r, "slug");
        let root = jstr(r, "root");
        let bytes = ju64(r, "bytes");
        let pct = 100.0 * bytes as f64 / max_bytes as f64;
        let link = format!(
            r#"<a class="mono" href="/tile/plocate?q={}">{}</a>"#,
            pct_encode(chroot),
            html_esc(chroot)
        );
        let badge_html = if slug.is_empty() {
            String::new()
        } else {
            format!(" {}", badge(slug))
        };
        let search = format!("{chroot} {root}");
        let _ = write!(
            &mut chroot_rows,
            r#"<tr class="row" data-section="chroots" data-search="{}"><td>{}{}<div class="subpath">{}</div></td><td class="num">{}</td><td class="num">{}</td><td class="num">{}<div class="bar"><span style="width:{:.1}%"></span></div></td></tr>"#,
            html_esc(&search),
            link,
            badge_html,
            html_esc(root),
            ju64(r, "entries"),
            ju64(r, "files"),
            human_bytes(bytes),
            pct,
        );
    }

    let mut code_rows = String::new();
    for r in code {
        let dir = jstr(r, "dir");
        let chroot = jstr(r, "chroot");
        let base = dir.rsplit('/').next().unwrap_or(dir);
        let search = format!("{dir} {chroot}");
        let _ = write!(
            &mut code_rows,
            r#"<tr class="row" data-section="code" data-search="{}"><td><span class="mono">{}</span></td><td>{}</td><td class="num">{}</td><td class="num">{}</td><td><a href="/tile/plocate?q={}">search</a></td></tr>"#,
            html_esc(&search),
            html_esc(&compact(dir, 140)),
            html_esc(chroot),
            ju64(r, "files"),
            human_bytes(ju64(r, "bytes")),
            pct_encode(base),
        );
    }

    let mut chat_rows = String::new();
    for r in chats {
        let rel = jstr(r, "rel_path");
        let chroot = jstr(r, "chroot");
        let base = rel.rsplit('/').next().unwrap_or(rel);
        let search = format!("{rel} {chroot}");
        let _ = write!(
            &mut chat_rows,
            r#"<tr class="row" data-section="chats" data-search="{}"><td><span class="mono">{}</span></td><td>{}</td><td>{}</td><td class="num">{}</td><td><a href="/tile/plocate?q={}">locate</a> · <a href="/tile/pastebin-zos">pastebin</a> · <a href="/chat">chat</a></td></tr>"#,
            html_esc(&search),
            html_esc(&compact(rel, 140)),
            html_esc(chroot),
            html_esc(jstr(r, "kind")),
            human_bytes(ju64(r, "size")),
            pct_encode(base),
        );
    }

    let mut url_rows = String::new();
    for r in urls {
        let url = jstr(r, "url");
        let src = jstr(r, "source");
        let repo = jstr(r, "repo");
        let chroot = jstr(r, "chroot");
        let context = [chroot, repo]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let search = format!("{url} {src} {context}");
        let context_html = if context.is_empty() {
            String::new()
        } else {
            format!(r#"<div class=subpath>{}</div>"#, html_esc(&context))
        };
        let _ = write!(
            &mut url_rows,
            r#"<tr class="row" data-section="urls" data-search="{}"><td><a href="{}" target="_blank" rel="noopener noreferrer">{}</a>{}</td><td><span class="mono">{}</span></td><td class="num">{}</td></tr>"#,
            html_esc(&search),
            html_esc(url),
            html_esc(&compact(url, 110)),
            context_html,
            html_esc(&compact(src, 150)),
            human_bytes(ju64(r, "size")),
        );
    }

    let body = format!(
        r#"
<header>
  <div class="eyebrow">ZOS · Postgres · pgvector</div>
  <h1>disk usage <span class="dim">— chats, code, git projects, URLs</span></h1>
  <div class="sub">Live from <code>zos_inodes</code> + <code>zos_plocate_paths</code> · {now}</div>
  <div class="chips">
    <div class="chip"><b>{}</b><span>chroots</span></div>
    <div class="chip"><b>{}</b><span>file bytes</span></div>
    <div class="chip"><b>{}</b><span>inode entries</span></div>
    <div class="chip"><b>{}</b><span>files</span></div>
    <div class="chip"><b>{}</b><span>git repos shown</span></div>
    <div class="chip"><b>{}</b><span>plocate paths</span></div>
  </div>
  <div class="bar links">
    <a href="/tile/diskgraph">diskgraph</a>
    <a href="/tile/plocate">plocate</a>
    <a href="/tile/pastebin-zos">pastebin tile</a>
    <a href="/chat">chat</a>
    <a href="/selfhost">selfhost board</a>
  </div>
</header>

<div class="controls">
  <input id="q" type="search" value="{}" placeholder="filter paths, repos, URLs, chroots…" autocomplete="off">
  <div class="tabs">{nav}</div>
</div>

<section data-section="projects">
  <h2>Projects <span class="dim">· git repositories by disk usage (top {})</span></h2>
  {}
</section>

<section data-section="chroots">
  <h2>Disk usage by chroot</h2>
  {}
</section>

<section data-section="code">
  <h2>Code directories <span class="dim">· source extensions by bytes</span></h2>
  {}
</section>

<section data-section="chats">
  <h2>Chats / posts on disk <span class="dim">· pastebin, spool, relay, room paths</span></h2>
  <p class="hint">Match these paths to live surfaces: <a href="/tile/pastebin-zos">pastebin tile</a>, <a href="/tile/plocate">plocate search</a>, <a href="/chat">chat</a>.</p>
  {}
</section>

<section data-section="urls">
  <h2>URLs / docs <span class="dim">· links extracted from README/docs files on disk</span></h2>
  {}
</section>

<footer>
  tile: <code>/tile/disk-usage</code> · provider: zos-disk-usage (Rust native + wasm) · queries <code>zos_inodes</code>, <code>zos_chroots</code>, <code>zos_plocate_paths</code>
  · git repositories are matched by <code>.git</code> paths; host doc URLs include project READMEs and <code>~/DOCS</code>.
  · add <code>?fresh=1</code> to bypass the 30s cache.
</footer>
"#,
        chroots.len(),
        human_bytes(total_bytes),
        total_entries,
        total_files,
        repos.len(),
        plocate_paths,
        html_esc(q),
        repos.len(),
        table_html(
            "projects",
            &["repository", "chroot", "files", "bytes", ""],
            &project_rows,
            &["files", "bytes"]
        ),
        table_html(
            "chroots",
            &["chroot / root", "entries", "files", "bytes"],
            &chroot_rows,
            &["entries", "files", "bytes"]
        ),
        table_html(
            "code",
            &["directory", "chroot", "files", "bytes", ""],
            &code_rows,
            &["files", "bytes"]
        ),
        table_html(
            "chats",
            &["path", "chroot", "kind", "bytes", "links"],
            &chat_rows,
            &["bytes"]
        ),
        table_html(
            "urls",
            &["URL", "source file on disk", "size"],
            &url_rows,
            &["size"]
        ),
    );

    let active_tab = serde_json::to_string(tab).unwrap_or_else(|_| "\"all\"".to_string());
    let template = r####"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>disk usage · chats, code, git projects, URLs</title>
<style>
  :root { color-scheme: dark; --bg:#0b0d10; --panel:#111620; --line:#1d2740; --ink:#d7dde5; --dim:#8fa6bb; --acc:#6fd3ff; --hot:#ff8a5c; --ok:#5ce08a; }
  * { box-sizing: border-box; }
  body { margin:0; padding:18px; background:var(--bg); color:var(--ink); font:13px/1.45 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace; }
  a { color:var(--acc); text-decoration:none; } a:hover { text-decoration:underline; }
  header { margin-bottom:14px; }
  .eyebrow { color:var(--dim); font-size:10px; letter-spacing:.16em; text-transform:uppercase; }
  h1 { font-size:17px; font-weight:500; letter-spacing:.03em; margin:4px 0 2px; }
  h2 { font-size:13px; margin:20px 0 8px; color:#cfe7f5; }
  .dim,.hint,.sub,.subpath { color:var(--dim); }
  .sub { font-size:12px; } .hint { font-size:11px; margin:-2px 0 8px; }
  .subpath { font-size:11px; margin-top:2px; word-break:break-all; }
  .chips { display:flex; flex-wrap:wrap; gap:8px; margin:12px 0 8px; }
  .chip { background:var(--panel); border:1px solid var(--line); border-radius:6px; padding:7px 11px; min-width:105px; }
  .chip b { display:block; font-size:16px; color:var(--acc); font-weight:600; }
  .chip span { color:var(--dim); font-size:10px; }
  .links { display:flex; flex-wrap:wrap; gap:12px; margin:6px 0 0; font-size:12px; }
  .controls { position:sticky; top:0; z-index:3; background:var(--bg); padding:8px 0 10px; border-bottom:1px solid var(--line); }
  input[type=search] { width:min(520px,100%); background:var(--panel); border:1px solid var(--line); color:var(--ink); border-radius:6px; padding:7px 10px; font:inherit; }
  .tabs { display:flex; flex-wrap:wrap; gap:6px; margin-top:8px; }
  button.tab { background:var(--panel); border:1px solid var(--line); color:var(--dim); border-radius:6px; padding:5px 9px; font:inherit; cursor:pointer; }
  button.tab[aria-pressed=true] { background:var(--acc); color:#05131c; border-color:var(--acc); font-weight:600; }
  table { width:100%; border-collapse:collapse; margin-bottom:4px; }
  th { position:sticky; top:92px; background:var(--bg); color:var(--dim); font-size:10px; font-weight:400; letter-spacing:.08em; text-transform:uppercase; text-align:left; padding:7px 8px; border-bottom:1px solid var(--line); }
  th.num, td.num { text-align:right; white-space:nowrap; }
  td { padding:6px 8px; border-bottom:1px solid #131a26; vertical-align:top; }
  tr.row:hover { background:#0f151f; }
  .mono { word-break:break-word; }
  .badge { display:inline-block; margin-left:6px; padding:1px 5px; border:1px solid var(--line); border-radius:3px; color:var(--dim); font-size:10px; }
  .bar { height:3px; margin-top:4px; background:#172132; border-radius:2px; overflow:hidden; min-width:70px; }
  .bar span { display:block; height:100%; background:var(--acc); }
  section[hidden], tr[hidden] { display:none; }
  footer { color:var(--dim); font-size:11px; margin-top:22px; padding-top:9px; border-top:1px solid var(--line); }
  code { color:#9fd3a0; }
</style>
</head>
<body>
__BODY__
<script>
(function () {
  const q = document.getElementById('q');
  const tabs = Array.from(document.querySelectorAll('button.tab'));
  const sections = Array.from(document.querySelectorAll('section[data-section]'));
  const rows = Array.from(document.querySelectorAll('tr.row'));
  let active = __ACTIVE_TAB__;
  function apply() {
    const needle = (q.value || '').trim().toLowerCase();
    rows.forEach(r => {
      const hay = (r.dataset.search || '').toLowerCase();
      const sec = r.dataset.section || '';
      const visible = (active === 'all' || sec === active) && (!needle || hay.includes(needle));
      r.hidden = !visible;
    });
    sections.forEach(s => {
      const sec = s.dataset.section;
      s.hidden = !(active === 'all' || sec === active);
      if (!s.hidden) {
        const hasVisible = Array.from(s.querySelectorAll('tr.row')).some(r => !r.hidden);
        const empty = s.querySelector('.empty');
        if (hasVisible && empty) empty.remove();
      }
    });
  }
  tabs.forEach(btn => btn.addEventListener('click', () => {
    active = btn.dataset.tab || 'all';
    tabs.forEach(b => b.setAttribute('aria-pressed', b === btn ? 'true' : 'false'));
    apply();
  }));
  q.addEventListener('input', apply);
  apply();
})();
</script>
</body>
</html>"####;
    template
        .replace("__BODY__", &body)
        .replace("__ACTIVE_TAB__", &active_tab)
}

pub fn error_page(message: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>disk usage tile error</title>
<style>body{{font-family:ui-monospace,monospace;background:#0b0d10;color:#d7dde5;padding:24px}}code{{color:#ff8a5c;white-space:pre-wrap}}</style>
</head><body><h1>disk usage tile</h1><p class="dim">Could not load Postgres disk data.</p><pre><code>{}</code></pre></body></html>"#,
        html_esc(message)
    )
}

pub fn response_json(status: u16, body: &str, content_type: &str) -> String {
    json!({
        "status": status,
        "content_type": content_type,
        "headers": {},
        "body": body,
    })
    .to_string()
}

fn normalize_tab(tab: &str) -> &'static str {
    let tab = if tab == "git" { "projects" } else { tab };
    match tab {
        "all" => "all",
        "projects" => "projects",
        "chroots" => "chroots",
        "code" => "code",
        "chats" => "chats",
        "urls" => "urls",
        _ => "all",
    }
}

fn is_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub fn handle_request(request_json: &str, data_override: Option<&Value>) -> String {
    let request: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(err) => {
            return response_json(
                400,
                &format!("bad TileRequest: {err}"),
                "text/plain; charset=utf-8",
            );
        }
    };
    let empty = Map::new();
    let query = request
        .get("query")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let q = query
        .get("q")
        .map(|v| value_text(Some(v)))
        .unwrap_or_default()
        .trim()
        .to_string();
    let raw_tab = query
        .get("tab")
        .map(|v| value_text(Some(v)))
        .unwrap_or_default()
        .trim()
        .to_string();
    let tab = normalize_tab(&raw_tab);
    let force = query
        .get("fresh")
        .map(|v| value_text(Some(v)))
        .map(|s| is_truthy(&s))
        .unwrap_or(false);

    let data = if let Some(data) = data_override {
        data.clone()
    } else if let Some(data) = request.get("data").filter(|v| v.is_object()) {
        data.clone()
    } else {
        match load_live_data(force) {
            Ok(data) => data,
            Err(err) => {
                return response_json(
                    503,
                    &error_page(&err),
                    "text/html; charset=utf-8",
                );
            }
        }
    };

    let page = render_page(&data, &q, tab);
    response_json(200, &page, "text/html; charset=utf-8")
}

// ---------------------------------------------------------------- reports

fn md_esc(value: &str) -> String {
    value.replace('|', "\\|").replace('\n', " ")
}

pub fn md_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut lines = vec![
        format!("| {} |", headers.join(" | ")),
        format!(
            "| {} |",
            headers
                .iter()
                .map(|_| "---")
                .collect::<Vec<_>>()
                .join(" | ")
        ),
    ];
    for row in rows {
        let cells: Vec<String> = row.iter().map(|c| md_esc(c)).collect();
        lines.push(format!("| {} |", cells.join(" | ")));
    }
    lines.join("\n")
}

fn md_link(url: &str, text: Option<&str>) -> String {
    let label = text.unwrap_or(url);
    format!("[{}]({})", md_esc(label), md_esc(url))
}

fn col_str(row: &Value, key: &str) -> String {
    value_text(row.get(key))
}

fn col_u64(row: &Value, key: &str) -> u64 {
    ju64(row, key)
}

pub fn generate_reports(data: &Value) -> Vec<(String, String)> {
    let chroots = jarr(data, "chroots");
    let repos = jarr(data, "repos");
    let code = jarr(data, "code");
    let chats = jarr(data, "chats");
    let urls = jarr(data, "urls");
    let counts = data.get("counts").cloned().unwrap_or_else(|| json!({}));
    let trees = jarr(data, "trees");
    let exts = jarr(data, "exts");
    let now = timestamp_for(data);

    let total_entries: u64 = chroots.iter().map(|r| ju64(r, "entries")).sum();
    let total_files: u64 = chroots.iter().map(|r| ju64(r, "files")).sum();
    let total_bytes: u64 = chroots.iter().map(|r| ju64(r, "bytes")).sum();
    let summary = [
        format!("- Generated: {now}"),
        "- Source: Postgres `pgvector_example` tables `zos_inodes`, `zos_chroots`, `zos_plocate_paths`, `zos_plugin_tables`".to_string(),
        format!("- Chroots: {}", chroots.len()),
        format!("- Inode entries: {total_entries} ({total_files} files)"),
        format!("- Apparent file bytes: {total_bytes} ({})", human_bytes(total_bytes)),
        format!("- Plocate paths loaded: {}", ju64(&counts, "plocate_paths")),
        format!("- Git repositories shown: {}", repos.len()),
    ]
    .join("\n");

    let mut reports = Vec::new();

    // 1. Top projects
    let mut repo_rows = Vec::new();
    for (i, r) in repos.iter().take(50).enumerate() {
        let repo = col_str(r, "repo");
        let gh = github_url(&repo);
        repo_rows.push(vec![
            (i + 1).to_string(),
            repo,
            col_str(r, "chroot"),
            col_u64(r, "files").to_string(),
            human_bytes(col_u64(r, "bytes")),
            col_u64(r, "bytes").to_string(),
            gh.as_deref().map(|u| md_link(u, None)).unwrap_or_default(),
        ]);
    }
    let tree_rows: Vec<Vec<String>> = trees
        .iter()
        .take(25)
        .enumerate()
        .map(|(i, r)| {
            vec![
                (i + 1).to_string(),
                col_str(r, "tree"),
                col_str(r, "chroot"),
                col_u64(r, "files").to_string(),
                human_bytes(col_u64(r, "bytes")),
                col_u64(r, "bytes").to_string(),
            ]
        })
        .collect();
    reports.push(("disk-usage-top-projects.md".to_string(), [
        "# Top projects by disk usage".to_string(),
        String::new(),
        summary.clone(),
        String::new(),
        "Sizes are apparent file bytes from `zos_inodes` (not allocated block counts). Chroot paths may include bind-mounted mirrors, so the same bytes can appear more than once.".to_string(),
        String::new(),
        "## Top git projects".to_string(),
        String::new(),
        md_table(&["#", "repository", "chroot", "files", "bytes", "bytes (raw)", "github"], &repo_rows),
        String::new(),
        "## Top large directory trees (3 levels)".to_string(),
        String::new(),
        md_table(&["#", "tree", "chroot", "files", "bytes", "bytes (raw)"], &tree_rows),
        String::new(),
        "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=projects".to_string(),
        String::new(),
    ].join("\n")));

    // 2. Chroots
    let chroot_rows: Vec<Vec<String>> = chroots
        .iter()
        .map(|r| {
            vec![
                col_str(r, "chroot"),
                col_str(r, "slug"),
                col_u64(r, "entries").to_string(),
                col_u64(r, "files").to_string(),
                col_u64(r, "dirs").to_string(),
                col_u64(r, "symlinks").to_string(),
                human_bytes(col_u64(r, "bytes")),
                col_u64(r, "bytes").to_string(),
                col_str(r, "root"),
                format!("zos_chroot_{}", col_str(r, "slug")),
            ]
        })
        .collect();
    reports.push(("disk-usage-chroots.md".to_string(), [
        "# Disk usage by chroot".to_string(),
        String::new(),
        summary.clone(),
        String::new(),
        md_table(&["chroot", "slug", "entries", "files", "dirs", "symlinks", "bytes", "bytes (raw)", "root", "inode view"], &chroot_rows),
        String::new(),
        "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=chroots".to_string(),
        String::new(),
    ].join("\n")));

    // 3. Git projects
    let git_rows: Vec<Vec<String>> = repos
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let repo = col_str(r, "repo");
            let gh = github_url(&repo);
            vec![
                (i + 1).to_string(),
                repo.clone(),
                col_str(r, "chroot"),
                col_u64(r, "files").to_string(),
                human_bytes(col_u64(r, "bytes")),
                col_u64(r, "bytes").to_string(),
                gh.as_deref().map(|u| md_link(u, None)).unwrap_or_default(),
                format!(
                    "http://127.0.0.1:8090/tile/plocate?q={}",
                    pct_encode(&repo_label(&repo))
                ),
            ]
        })
        .collect();
    reports.push(("disk-usage-git-projects.md".to_string(), [
        "# Git projects by disk usage".to_string(),
        String::new(),
        summary.clone(),
        String::new(),
        md_table(&["#", "repository", "chroot", "files", "bytes", "bytes (raw)", "github", "plocate"], &git_rows),
        String::new(),
        "Repositories are derived from `zos_inodes` paths containing `.git` (working-tree repos and bare `*.git` repos). GitHub links are shown when the path maps to github.com or `github_com__<owner>__<repo>`.".to_string(),
        String::new(),
        "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=projects".to_string(),
        String::new(),
    ].join("\n")));

    // 4. Code footprint
    let ext_rows: Vec<Vec<String>> = exts
        .iter()
        .map(|r| {
            vec![
                col_str(r, "ext"),
                col_u64(r, "files").to_string(),
                human_bytes(col_u64(r, "bytes")),
                col_u64(r, "bytes").to_string(),
            ]
        })
        .collect();
    let code_rows: Vec<Vec<String>> = code
        .iter()
        .take(60)
        .enumerate()
        .map(|(i, r)| {
            vec![
                (i + 1).to_string(),
                col_str(r, "dir"),
                col_str(r, "chroot"),
                col_u64(r, "files").to_string(),
                human_bytes(col_u64(r, "bytes")),
                col_u64(r, "bytes").to_string(),
            ]
        })
        .collect();
    reports.push(("disk-usage-code.md".to_string(), [
        "# Code footprint by disk usage".to_string(),
        String::new(),
        summary.clone(),
        String::new(),
        "## Source bytes by extension".to_string(),
        String::new(),
        md_table(&["extension", "files", "bytes", "bytes (raw)"], &ext_rows),
        String::new(),
        "## Top code directories".to_string(),
        String::new(),
        md_table(&["#", "directory", "chroot", "files", "bytes", "bytes (raw)"], &code_rows),
        String::new(),
        "Excludes paths under `.git/`, `target/`, and `node_modules/`.".to_string(),
        String::new(),
        "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=code".to_string(),
        String::new(),
    ].join("\n")));

    // 5. Chats / posts
    let chat_rows: Vec<Vec<String>> = chats
        .iter()
        .enumerate()
        .map(|(i, r)| {
            vec![
                (i + 1).to_string(),
                col_str(r, "rel_path"),
                col_str(r, "chroot"),
                col_str(r, "kind"),
                human_bytes(col_u64(r, "size")),
                col_u64(r, "size").to_string(),
            ]
        })
        .collect();
    reports.push(("disk-usage-chats-posts.md".to_string(), [
        "# Chats and posts on disk".to_string(),
        String::new(),
        summary.clone(),
        String::new(),
        "Paths match chat/pastebin/spool/relay/rooms/posts (and `kant-pastebin`), excluding `.git/`, `target/`, and `node_modules/`.".to_string(),
        String::new(),
        md_table(&["#", "path", "chroot", "kind", "bytes", "bytes (raw)"], &chat_rows),
        String::new(),
        "Live surfaces: http://127.0.0.1:8090/tile/disk-usage?tab=chats · http://127.0.0.1:8090/tile/pastebin-zos · http://127.0.0.1:8090/tile/plocate".to_string(),
        String::new(),
    ].join("\n")));

    // 6. URLs / docs
    let url_rows: Vec<Vec<String>> = urls
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let url = col_str(r, "url");
            let context = [col_str(r, "chroot"), col_str(r, "repo")]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            vec![
                (i + 1).to_string(),
                md_link(&url, Some(&url)),
                col_str(r, "source"),
                human_bytes(col_u64(r, "size")),
                context,
            ]
        })
        .collect();
    reports.push(("disk-usage-urls-docs.md".to_string(), [
        "# URLs and docs on disk".to_string(),
        String::new(),
        summary.clone(),
        String::new(),
        format!("Extracted {} URLs from project READMEs, `~/DOCS/*.md`, and README/docs/URL files indexed in `zos_inodes`.", urls.len()),
        String::new(),
        md_table(&["#", "URL", "source file", "file bytes", "context"], &url_rows),
        String::new(),
        "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=urls".to_string(),
        String::new(),
    ].join("\n")));

    reports
}

pub fn report_meta(filename: &str) -> (String, String, String) {
    match filename {
        "disk-usage-top-projects.md" => (
            "disk usage · top projects".to_string(),
            "Top git projects and large directory trees by apparent file bytes from Postgres zos_inodes; includes GitHub links and raw byte counts.".to_string(),
            "disk-usage,top-projects,git,pgvector,inodes,plocate".to_string(),
        ),
        "disk-usage-chroots.md" => (
            "disk usage · chroots".to_string(),
            "Disk usage for all chroot roots from Postgres zos_inodes/zos_chroots, including entries, files, dirs, symlinks, bytes and views.".to_string(),
            "disk-usage,chroot,zos,pgvector,inodes".to_string(),
        ),
        "disk-usage-git-projects.md" => (
            "disk usage · git projects".to_string(),
            "Top 80 git projects (working-tree and bare repos) by disk usage, with chroot, file counts, bytes, GitHub links and plocate search links.".to_string(),
            "disk-usage,git,github,projects,pgvector,inodes".to_string(),
        ),
        "disk-usage-code.md" => (
            "disk usage · code footprint".to_string(),
            "Source code footprint by extension and top code directories by disk usage, excluding .git, target and node_modules.".to_string(),
            "disk-usage,code,footprint,pgvector,inodes".to_string(),
        ),
        "disk-usage-chats-posts.md" => (
            "disk usage · chats and posts".to_string(),
            "Chat, pastebin, spool, relay and post paths on disk with sizes from zos_inodes, linked to the live pastebin/plocate tile surfaces.".to_string(),
            "disk-usage,chats,pastebin,spool,posts,pgvector,inodes".to_string(),
        ),
        "disk-usage-urls-docs.md" => (
            "disk usage · URLs and docs".to_string(),
            "URLs extracted from project READMEs, ~/DOCS and chroot documentation files, linked to their source file and on-disk size.".to_string(),
            "disk-usage,urls,docs,readme,pgvector,inodes".to_string(),
        ),
        other => (
            other.trim_end_matches(".md").replace('-', " "),
            "Disk usage report from Postgres zos_inodes/zos_plocate_paths.".to_string(),
            "disk-usage,pgvector,inodes,plocate".to_string(),
        ),
    }
}

// ----------------------------------------------------------------- plugin

#[derive(Clone, Debug, Default)]
pub struct Config {
    raw: String,
}

fn build_config(raw: &str) -> Result<Config, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Config::default());
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|e| format!("config is not JSON: {e}"))?;
    if !value.is_object() {
        return Err("config is not an object".to_string());
    }
    Ok(Config { raw: trimmed.to_string() })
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

pub fn run_operation(operation: &str, input: &str) -> Result<Value, String> {
    run(&Config::default(), operation, input)
}

#[cfg(not(target_arch = "wasm32"))]
fn default_chat_state_path() -> PathBuf {
    if let Some(v) = std::env::var_os("ZOS_DISK_USAGE_CHAT") {
        return PathBuf::from(v);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config/zos/disk-usage-chat.json");
    }
    PathBuf::from("/tmp/zos-disk-usage-chat.json")
}

#[cfg(not(target_arch = "wasm32"))]
fn share_config_from_map(map: &Map<String, Value>) -> kant_share::ShareConfig {
    let mut cfg = kant_share::ShareConfig::from_json(&Value::Object(map.clone()));
    if !map.contains_key("state") && std::env::var_os("ZOS_SHARE_STATE").is_none() {
        cfg.state_path = default_chat_state_path();
    }
    cfg
}

#[cfg(not(target_arch = "wasm32"))]
fn share_op(map: &Map<String, Value>) -> Result<Value, String> {
    let data = if let Some(data) = map.get("data").filter(|v| v.is_object()) {
        data.clone()
    } else {
        let fresh = map
            .get("fresh")
            .map(|v| is_truthy(&value_text(Some(v))))
            .unwrap_or(false);
        load_live_data(fresh)?
    };
    let bytes =
        serde_json::to_vec(&data).map_err(|e| format!("serialize disk-usage data: {e}"))?;
    let mut file_name = value_text(map.get("name"));
    if file_name.trim().is_empty() {
        file_name = value_text(map.get("filename"));
    }
    if file_name.trim().is_empty() {
        file_name = "disk-usage-data.json".to_string();
    }
    let cfg = share_config_from_map(map);
    if let Some(invite) = map
        .get("invite")
        .or_else(|| map.get("link"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let _ = kant_share::join_invite(&cfg, invite)?;
    }
    let mut result = kant_share::share_payload(&cfg, &bytes, &file_name, "application/json")?;
    result["plugin"] = json!(NAME);
    result["kind"] = json!("disk-usage");
    if let Some(out) = map
        .get("out")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let text = format!(
            "{}\n",
            serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
        );
        kant_share::write_secret_file(Path::new(out), text.as_bytes())?;
        result["out"] = json!(out);
    }
    Ok(result)
}

#[cfg(target_arch = "wasm32")]
fn share_op(_map: &Map<String, Value>) -> Result<Value, String> {
    Err("share needs the native plugin or CLI (Postgres, curl, and writable IPFS assets)".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn join_op(map: &Map<String, Value>) -> Result<Value, String> {
    let text = ["invite", "link", "text", "raw"]
        .iter()
        .find_map(|k| map.get(*k).and_then(Value::as_str))
        .ok_or_else(|| "join needs `invite`, `link`, or `text`".to_string())?;
    let cfg = share_config_from_map(map);
    kant_share::join_invite(&cfg, text)
}

#[cfg(target_arch = "wasm32")]
fn join_op(_map: &Map<String, Value>) -> Result<Value, String> {
    Err("join needs the native plugin or CLI".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn read_op(map: &Map<String, Value>) -> Result<Value, String> {
    let cfg = share_config_from_map(map);
    kant_share::read_room(&cfg)
}

#[cfg(target_arch = "wasm32")]
fn read_op(_map: &Map<String, Value>) -> Result<Value, String> {
    Err("read needs the native plugin or CLI".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_op(map: &Map<String, Value>) -> Result<Value, String> {
    let cfg = share_config_from_map(map);
    let (plain, mut meta) = kant_share::fetch_payload(&cfg, &Value::Object(map.clone()))?;
    let stdout = map.get("stdout").and_then(Value::as_bool).unwrap_or(false);
    let explicit_out = map
        .get("out")
        .or_else(|| map.get("output"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    if stdout {
        meta["out"] = Value::Null;
    } else {
        let out = explicit_out
            .or_else(|| meta.get("name").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "disk-usage-data.json".to_string());
        kant_share::write_secret_file(Path::new(&out), &plain)?;
        meta["out"] = json!(out);
    }
    if map.get("include_text").and_then(Value::as_bool).unwrap_or(false) {
        if let Ok(text) = String::from_utf8(plain.clone()) {
            meta["text"] = json!(text);
        }
    }
    if map
        .get("include_data")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let value: Value = serde_json::from_slice(&plain)
            .map_err(|e| format!("decrypted file is not disk-usage JSON: {e}"))?;
        meta["data"] = value;
    }
    meta["plugin"] = json!(NAME);
    Ok(meta)
}

#[cfg(target_arch = "wasm32")]
fn fetch_op(_map: &Map<String, Value>) -> Result<Value, String> {
    Err("fetch needs the native plugin or CLI".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn invite_op(map: &Map<String, Value>) -> Result<Value, String> {
    let cfg = share_config_from_map(map);
    kant_share::invite_link(&cfg)
}

#[cfg(target_arch = "wasm32")]
fn invite_op(_map: &Map<String, Value>) -> Result<Value, String> {
    Err("invite needs the native plugin or CLI".into())
}

fn run(config: &Config, operation: &str, input: &str) -> Result<Value, String> {
    let op = operation.trim().to_ascii_lowercase();
    let map = input_object(input)?;
    let _ = &config.raw;
    match op.as_str() {
        "about" | "status" => Ok(json!({
            "ok": true,
            "plugin": NAME,
            "version": VERSION,
            "description": DESCRIPTION,
            "engine": "rust (native cdylib + ELF + wasm32-unknown-unknown)",
            "operations": OPERATIONS,
            "share": {
                "protocol": "KZPUB1 + KZC1 + witnessed kzchat room",
                "native_only": ["share", "join", "read", "fetch", "invite"],
                "state_env": "ZOS_DISK_USAGE_CHAT or ZOS_SHARE_STATE",
                "default_state": "~/.config/zos/disk-usage-chat.json (mode 0600)",
                "loader": "open the invite link on /loader; data decrypts in the browser",
            },
            "native_bin": "crates/zos-disk-usage/target/release/zos-disk-usage",
            "native_lib": "crates/zos-disk-usage/target/release/libzos_disk_usage.so",
            "wasm_asset": "assets/disk-usage.wasm",
            "wasm_exports": [
                "disk_usage_alloc",
                "disk_usage_free",
                "disk_usage_health",
                "disk_usage_render",
                "disk_usage_response"
            ],
            "worker_route": "/tile/disk-usage",
            "static_client": "assets/disk-usage.html",
        })),
        "tile" => Ok(json!({
            "ok": true,
            "tile": "disk-usage",
            "title": "disk usage · chats, code, git projects, URLs",
            "engine": "rust/wasm",
            "actions": ["status", "about", "data", "snapshot", "render", "response", "reports", "share", "join", "read", "fetch", "invite"],
            "route": "/tile/disk-usage",
            "static": "/disk-usage",
        })),
        "config" => Ok(json!({
            "ok": true,
            "plugin": NAME,
            "dsn_source": "PGVECTOR_DSN, DATABASE_URL, or dbname=pgvector_example user=<current>",
            "cache_ttl_seconds": CACHE_TTL_SECONDS,
            "cache_path_env": "ZOS_DISK_USAGE_CACHE",
            "share_state_env": "ZOS_DISK_USAGE_CHAT",
            "share_relay_env": "ZOS_SHARE_RELAY",
            "share_loader_env": "ZOS_SHARE_LOADER",
            "share_cf_root_env": "IPFS_PUBLIC_ROOT",
            "share_cf_url_env": "IPFS_PUBLIC_BASE",
        })),
        "data" | "snapshot" => {
            let fresh = map
                .get("fresh")
                .map(|v| is_truthy(&value_text(Some(v))))
                .unwrap_or(false);
            let data = load_live_data(fresh)?;
            Ok(json!({"ok": true, "data": data}))
        }
        "render" => {
            let data = if let Some(data) = map.get("data").filter(|v| v.is_object()) {
                data.clone()
            } else {
                let fresh = map
                    .get("fresh")
                    .map(|v| is_truthy(&value_text(Some(v))))
                    .unwrap_or(false);
                load_live_data(fresh)?
            };
            let q = value_text(map.get("q"));
            let raw_tab = value_text(map.get("tab"));
            let tab = normalize_tab(raw_tab.trim());
            let html = render_page(&data, q.trim(), tab);
            Ok(json!({"ok": true, "status": 200, "content_type": "text/html; charset=utf-8", "html": html}))
        }
        "response" => {
            let data_override = map.get("data").filter(|v| v.is_object());
            let request_value = if let Some(request) = map.get("request") {
                request.clone()
            } else {
                let mut req = map.clone();
                req.remove("data");
                Value::Object(req)
            };
            let response_text = handle_request(&request_value.to_string(), data_override);
            let response: Value = serde_json::from_str(&response_text)
                .map_err(|e| format!("response JSON error: {e}"))?;
            Ok(json!({"ok": true, "response": response}))
        }
        "reports" => {
            let data = if let Some(data) = map.get("data").filter(|v| v.is_object()) {
                data.clone()
            } else {
                let fresh = map
                    .get("fresh")
                    .map(|v| is_truthy(&value_text(Some(v))))
                    .unwrap_or(false);
                load_live_data(fresh)?
            };
            let reports = generate_reports(&data);
            let mut out = Map::new();
            for (name, content) in reports {
                out.insert(name, Value::String(content));
            }
            Ok(json!({"ok": true, "reports": out}))
        }
        "share" | "capture" => share_op(&map),
        "join" => join_op(&map),
        "read" | "watch" => read_op(&map),
        "fetch" | "pull" => fetch_op(&map),
        "invite" => invite_op(&map),
        other => Err(format!(
            "unknown operation '{other}' (expected one of: {})",
            OPERATIONS.join(", ")
        )),
    }
}

// ------------------------------------------------------------------- wasm

fn return_payload(payload: &[u8]) -> *mut u8 {
    let total = 8 + payload.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&(total as u64).to_le_bytes());
    out.extend_from_slice(payload);
    let boxed = out.into_boxed_slice();
    Box::into_raw(boxed) as *mut u8
}

fn read_bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

fn read_str(ptr: *const u8, len: usize) -> String {
    String::from_utf8_lossy(read_bytes(ptr, len)).into_owned()
}

#[no_mangle]
pub extern "C" fn disk_usage_alloc(len: usize) -> *mut u8 {
    let n = len.max(1);
    let boxed = vec![0u8; n].into_boxed_slice();
    Box::into_raw(boxed) as *mut u8
}

#[no_mangle]
pub extern "C" fn disk_usage_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        let slice = std::ptr::slice_from_raw_parts_mut(ptr, len);
        unsafe {
            drop(Box::from_raw(slice));
        }
    }
}

#[no_mangle]
pub extern "C" fn disk_usage_health() -> *mut u8 {
    let body = json!({
        "ok": true,
        "name": NAME,
        "version": VERSION,
        "engine": "rust/wasm",
    })
    .to_string();
    return_payload(body.as_bytes())
}

#[no_mangle]
pub extern "C" fn disk_usage_render(
    data_ptr: *const u8,
    data_len: usize,
    q_ptr: *const u8,
    q_len: usize,
    tab_ptr: *const u8,
    tab_len: usize,
) -> *mut u8 {
    let data_text = read_str(data_ptr, data_len);
    let data: Value = match serde_json::from_str(&data_text) {
        Ok(v) => v,
        Err(err) => {
            let page = error_page(&format!("data snapshot is not JSON: {err}"));
            return return_payload(page.as_bytes());
        }
    };
    let q = read_str(q_ptr, q_len);
    let tab = normalize_tab(read_str(tab_ptr, tab_len).trim());
    let page = render_page(&data, q.trim(), tab);
    return_payload(page.as_bytes())
}

#[no_mangle]
pub extern "C" fn disk_usage_response(
    request_ptr: *const u8,
    request_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> *mut u8 {
    let request = read_str(request_ptr, request_len);
    let data = if data_len > 0 {
        let data_text = read_str(data_ptr, data_len);
        match serde_json::from_str::<Value>(&data_text) {
            Ok(value) if value.is_object() => Some(value),
            Ok(_) => {
                let body = response_json(
                    503,
                    &error_page("data snapshot is not a JSON object"),
                    "text/html; charset=utf-8",
                );
                return return_payload(body.as_bytes());
            }
            Err(err) => {
                let body = response_json(
                    503,
                    &error_page(&format!("data snapshot is not JSON: {err}")),
                    "text/html; charset=utf-8",
                );
                return return_payload(body.as_bytes());
            }
        }
    } else {
        None
    };
    let body = handle_request(&request, data.as_ref());
    return_payload(body.as_bytes())
}

fn read_c_string(ptr: *const std::os::raw::c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { std::ffi::CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

const NAME_C: &[u8] = b"zos-disk-usage\0";
const VERSION_C: &[u8] = b"0.1.0\0";
const DESCRIPTION_C: &[u8] = b"zos-disk-usage \xe2\x80\x94 disk usage tile over Postgres zos_inodes: native ZOS FFI plugin, Worker wasm server, and Cloudflare static wasm client\0";

#[no_mangle]
pub extern "C" fn zos_plugin_name() -> *const std::os::raw::c_char {
    NAME_C.as_ptr() as *const std::os::raw::c_char
}

#[no_mangle]
pub extern "C" fn zos_plugin_version() -> *const std::os::raw::c_char {
    VERSION_C.as_ptr() as *const std::os::raw::c_char
}

#[no_mangle]
pub extern "C" fn zos_plugin_description() -> *const std::os::raw::c_char {
    DESCRIPTION_C.as_ptr() as *const std::os::raw::c_char
}

#[no_mangle]
pub extern "C" fn zos_plugin_init(
    config_json: *const std::os::raw::c_char,
) -> *mut std::os::raw::c_void {
    let result = std::panic::catch_unwind(|| {
        let raw = read_c_string(config_json);
        build_config(&raw)
    });
    match result {
        Ok(Ok(config)) => Box::into_raw(Box::new(config)) as *mut std::os::raw::c_void,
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
pub extern "C" fn zos_plugin_destroy(handle: *mut std::os::raw::c_void) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle as *mut Config) });
    }
}

#[no_mangle]
pub extern "C" fn zos_plugin_free_string(ptr: *mut std::os::raw::c_char) {
    if !ptr.is_null() {
        drop(unsafe { std::ffi::CString::from_raw(ptr) });
    }
}

#[no_mangle]
pub extern "C" fn zos_plugin_invoke(
    handle: *mut std::os::raw::c_void,
    operation: *const std::os::raw::c_char,
    input: *const std::os::raw::c_char,
) -> *mut std::os::raw::c_char {
    let answer = std::panic::catch_unwind(|| {
        if handle.is_null() {
            return json!({"ok": false, "error": "no handle: zos_plugin_init refused config"});
        }
        let config = unsafe { &*(handle as *const Config) };
        let operation = read_c_string(operation);
        let input = read_c_string(input);
        match run(config, &operation, &input) {
            Ok(value) => value,
            Err(e) => json!({"ok": false, "error": e}),
        }
    })
    .unwrap_or_else(|_| json!({"ok": false, "error": "the plugin panicked; no answer"}));

    match std::ffi::CString::new(answer.to_string()) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ffi::CString::new(r#"{"ok":false,"error":"answer contains a NUL"}"#)
            .expect("literal")
            .into_raw(),
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_data() -> Value {
        json!({
            "generated_at": "2026-12-29 12:00 UTC",
            "chroots": [
                {"chroot": "chroot-ci", "slug": "ci", "root": "/mnt/data3/chroot/ci", "entries": 10, "files": 8, "dirs": 2, "symlinks": 0, "bytes": 2048}
            ],
            "repos": [
                {"chroot": "chroot-ci", "repo": "github_com__jmikedupont2__freebuff2", "files": 4, "bytes": 4096}
            ],
            "code": [
                {"chroot": "chroot-ci", "dir": "home/me/projects/freebuff2/crates", "files": 3, "bytes": 1024}
            ],
            "chats": [
                {"chroot": "chroot-ci", "rel_path": "var/lib/kant-pastebin/posts/1.md", "kind": "file", "size": 512}
            ],
            "urls": [
                {"url": "https://github.com/jmikedupont2/freebuff2", "source": "/home/me/projects/freebuff2/README.md", "chroot": "", "size": 100, "repo": ""}
            ],
            "counts": {"plocate_paths": 7, "inode_pages": 2},
            "trees": [{"chroot": "chroot-ci", "tree": "home/me/projects", "files": 3, "bytes": 1024}],
            "exts": [{"ext": "rs", "files": 3, "bytes": 900}]
        })
    }

    #[test]
    fn helpers_match_expected_formats() {
        assert_eq!(human_bytes(1024), "1.0 KB");
        assert_eq!(clean_url("https://example.com/a.,;:"), "https://example.com/a");
        assert_eq!(
            github_url("github_com__jmikedupont2__freebuff2"),
            Some("https://github.com/jmikedupont2/freebuff2".to_string())
        );
        assert_eq!(repo_label("/home/me/github.com/a/b.git"), "b.git");
        assert_eq!(
            extract_urls("see https://example.com/a and http://x.test/b)."),
            vec!["https://example.com/a".to_string(), "http://x.test/b".to_string()]
        );
    }

    #[test]
    fn renders_page_from_snapshot() {
        let html = render_page(&sample_data(), "chroot-ci", "projects");
        assert!(html.contains("disk usage"));
        assert!(html.contains("chroot-ci"));
        assert!(html.contains("https://github.com/jmikedupont2/freebuff2"));
        assert!(html.contains("data-section=\"urls\""));
        assert!(html.contains("let active = \"projects\";"));
    }

    #[test]
    fn response_uses_supplied_data_without_postgres() {
        let data = sample_data();
        let response = handle_request(
            r#"{"mount":"disk-usage","query":{"tab":"git","q":"freebuff2"}}"#,
            Some(&data),
        );
        let value: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(value["status"], 200);
        assert!(value["body"].as_str().unwrap().contains("freebuff2"));
    }

    #[test]
    fn reports_include_all_six_documents() {
        let reports = generate_reports(&sample_data());
        let names: Vec<String> = reports.iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(names.len(), 6);
        assert!(names.contains(&"disk-usage-top-projects.md".to_string()));
        assert!(reports
            .iter()
            .any(|(n, c)| n == "disk-usage-urls-docs.md" && c.contains("github.com")));
    }

    #[test]
    fn plugin_about_and_unknown() {
        let cfg = Config::default();
        let about = run(&cfg, "about", "{}").unwrap();
        assert_eq!(about["plugin"], "zos-disk-usage");
        assert!(run(&cfg, "nope", "{}").unwrap_err().contains("unknown operation"));
    }

    #[test]
    fn wasm_exports_render_without_postgres() {
        let data = sample_data().to_string();
        let html_ptr = disk_usage_render(
            data.as_ptr(),
            data.len(),
            std::ptr::null(),
            0,
            b"urls".as_ptr(),
            4,
        );
        let total = unsafe { *(html_ptr as *const u64) } as usize;
        let html = String::from_utf8_lossy(unsafe {
            std::slice::from_raw_parts(html_ptr.add(8), total - 8)
        })
        .into_owned();
        assert!(html.contains("disk usage"));
        assert!(html.contains("let active = \"urls\";"));
    }
}
