//! Local repository manager for the self-hosted board.
//!
//! Only enabled in `ipfs-public serve`. Repositories are limited to the
//! directories passed with `--repos-dir`; mutating calls require a same-origin
//! request so a random web page cannot drive the local API.
//!
//! Mutations never delete tracked files: large-file pruning scans only ignored
//! and untracked paths reported by `git ls-files --others --ignored`.

use super::{Config, Request, Response};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const DEFAULT_MIN_BYTES: u64 = 10 * 1024 * 1024;
const MAX_PATTERNS: usize = 32;
const MAX_PATTERN_LEN: usize = 200;
const MAX_SCAN_ROWS: usize = 1000;
const MAX_STATUS_ROWS: usize = 200;

fn default_patterns() -> Vec<String> {
    [
        "target/**",
        "crates/**/target/**",
        "publish/work/**",
        "publish/iso/**",
        "publish/bootstrap/**",
        "publish/bootstrap-packages/**",
        "node_modules/**",
        ".venv/**",
        "__pycache__/**",
        "dist/**",
        "build/**",
        "*.pyc",
        "*.iso",
        "*.age",
        "*.tar.gz",
        "*.tar.xz",
        "*.tar.zst",
        "*.zip",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn local_origin_ok(req: &Request) -> bool {
    let Some(origin) = req.headers.get("origin") else {
        return true;
    };
    let Some(host) = req.headers.get("host") else {
        return false;
    };
    let host = host.trim().to_ascii_lowercase();
    let origin = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("git not available: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if stdout.is_empty() {
            stderr
        } else if stderr.is_empty() {
            stdout
        } else {
            format!("{stdout}\n{stderr}")
        })
    } else if !stderr.is_empty() {
        Err(stderr)
    } else if !stdout.is_empty() {
        Err(stdout)
    } else {
        Err(format!("git {} failed", args.join(" ")))
    }
}

fn du_bytes(path: &Path) -> u64 {
    if let Ok(out) = Command::new("du").arg("-sb").arg("--").arg(path).output() {
        if out.status.success() {
            if let Ok(text) = String::from_utf8(out.stdout) {
                if let Some(first) = text.split_whitespace().next() {
                    if let Ok(bytes) = first.parse::<u64>() {
                        return bytes;
                    }
                }
            }
        }
    }
    walk_size(path)
}

fn walk_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            total = total.saturating_add(walk_size(&entry.path()));
        }
    }
    total
}

fn discover_repos(config: &Config) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in &config.repos_dirs {
        let Ok(root) = fs::canonicalize(root) else {
            continue;
        };
        if root.join(".git").exists() {
            out.push(root.clone());
        }
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name() else {
                    continue;
                };
                if name.to_string_lossy().starts_with('.') {
                    continue;
                }
                if path.is_dir() && path.join(".git").exists() {
                    out.push(fs::canonicalize(&path).unwrap_or(path));
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn resolve_repo(config: &Config, value: &str) -> Result<PathBuf, String> {
    let wanted = value.trim();
    if wanted.is_empty() {
        return Err("missing repo".to_string());
    }
    let repos = discover_repos(config);
    let wanted_path = fs::canonicalize(wanted).ok();
    let mut name_matches = Vec::new();
    for repo in &repos {
        if repo.to_string_lossy() == wanted || wanted_path.as_ref() == Some(repo) {
            return Ok(repo.clone());
        }
        if repo.file_name().map(|n| n.to_string_lossy() == wanted).unwrap_or(false) {
            name_matches.push(repo.clone());
        }
    }
    if name_matches.len() == 1 {
        return Ok(name_matches.remove(0));
    }
    Err(format!(
        "unknown repo `{wanted}` (not among the repositories under configured --repos-dir)"
    ))
}

fn git_status(repo: &Path) -> (usize, Vec<Value>) {
    let out = match Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["status", "--porcelain=v1", "-z"])
        .output()
    {
        Ok(out) if out.status.success() => out,
        _ => return (0, Vec::new()),
    };
    let mut entries = Vec::new();
    let mut total = 0usize;
    let mut parts = out.stdout.split(|b| *b == 0).filter(|p| !p.is_empty());
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let code = String::from_utf8_lossy(&entry[..2]).to_string();
        let path = String::from_utf8_lossy(&entry[3..]).to_string();
        total += 1;
        if entries.len() < MAX_STATUS_ROWS {
            entries.push(json!({"code": code, "path": path}));
        }
        if code.starts_with('R') || code.starts_with('C') {
            let _ = parts.next();
        }
    }
    (total, entries)
}

fn list_branches(repo: &Path) -> Vec<Value> {
    let out = git(
        repo,
        &[
            "for-each-ref",
            "--format=%(HEAD)\t%(refname:short)\t%(objectname:short)\t%(upstream:short)\t%(upstream:track)",
            "refs/heads",
        ],
    )
    .unwrap_or_default();
    let mut branches = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 2 || parts[1].is_empty() {
            continue;
        }
        branches.push(json!({
            "name": parts[1],
            "current": parts[0].trim() == "*",
            "head": parts.get(2).copied().unwrap_or(""),
            "upstream": parts.get(3).copied().unwrap_or(""),
            "track": parts.get(4).copied().unwrap_or(""),
        }));
    }
    branches.sort_by(|a, b| {
        let ac = a["current"].as_bool().unwrap_or(false);
        let bc = b["current"].as_bool().unwrap_or(false);
        bc.cmp(&ac)
            .then_with(|| a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")))
    });
    branches
}

fn list_remote_branches(repo: &Path) -> Vec<Value> {
    let out = git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname:short)\t%(objectname:short)",
            "refs/remotes",
        ],
    )
    .unwrap_or_default();
    let mut branches = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 2 || parts[0].ends_with("/HEAD") {
            continue;
        }
        branches.push(json!({"name": parts[0], "head": parts[1]}));
    }
    branches
}

fn list_remotes(repo: &Path) -> Vec<Value> {
    let out = git(repo, &["remote", "-v"]).unwrap_or_default();
    let mut seen = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let key = format!("{} {}", parts[0], parts[1]);
        if seen.iter().any(|k: &String| k == &key) {
            continue;
        }
        seen.push(key);
    }
    seen.into_iter()
        .map(|line| {
            let (name, url) = line.split_once(' ').unwrap_or((line.as_str(), ""));
            json!({"name": name, "url": url})
        })
        .collect()
}

fn list_stashes(repo: &Path) -> Vec<Value> {
    let out = git(
        repo,
        &["stash", "list", "--format=%gd%x1f%gs%x1f%cr"],
    )
    .unwrap_or_default();
    let mut stashes = Vec::new();
    for (index, line) in out.lines().enumerate() {
        let parts: Vec<&str> = line.split('\x1f').collect();
        if parts.len() < 2 {
            continue;
        }
        let parsed_index = parts[0]
            .trim_start_matches("stash@{")
            .trim_end_matches('}')
            .parse::<usize>()
            .unwrap_or(index);
        stashes.push(json!({
            "ref": parts[0],
            "index": parsed_index,
            "subject": parts[1],
            "when": parts.get(2).copied().unwrap_or(""),
        }));
    }
    stashes
}

fn worktree_blocks(repo: &Path) -> Vec<Vec<(String, String)>> {
    let out = git(repo, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut blocks = Vec::new();
    let mut current: Vec<(String, String)> = Vec::new();
    for line in out.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                blocks.push(std::mem::take(&mut current));
            }
        } else if let Some((key, value)) = line.split_once(' ') {
            current.push((key.to_string(), value.to_string()));
        } else {
            current.push((line.to_string(), String::new()));
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    blocks
}

fn list_worktrees(repo: &Path) -> Vec<Value> {
    let repo_canonical = fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let mut worktrees = Vec::new();
    for block in worktree_blocks(repo) {
        let field = |key: &str| {
            block
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };
        let Some(path) = field("worktree") else {
            continue;
        };
        let path_buf = PathBuf::from(&path);
        let canonical = fs::canonicalize(&path_buf).unwrap_or_else(|_| path_buf.clone());
        let branch = field("branch").map(|b| b.trim_start_matches("refs/heads/").to_string());
        let (dirty_count, _) = git_status(&canonical);
        let mut item = json!({
            "path": path,
            "head": field("HEAD").unwrap_or_default(),
            "branch": branch,
            "detached": block.iter().any(|(k, _)| k == "detached"),
            "bare": block.iter().any(|(k, _)| k == "bare"),
            "locked": block.iter().any(|(k, _)| k == "locked"),
            "prunable": field("prunable"),
            "dirty_count": dirty_count,
            "current": canonical == repo_canonical,
            "exists": path_buf.exists(),
        });
        if let Some(locked) = field("locked") {
            if !locked.is_empty() {
                item["locked_reason"] = json!(locked);
            }
        }
        worktrees.push(item);
    }
    worktrees
}

fn repo_json(path: &Path) -> Value {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let branch_raw = git(&canonical, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let detached = branch_raw.is_empty() || branch_raw == "HEAD";
    let head = git(&canonical, &["rev-parse", "--short=12", "HEAD"]).unwrap_or_default();
    let (dirty_count, dirty) = git_status(&canonical);
    json!({
        "id": canonical.to_string_lossy(),
        "path": canonical.to_string_lossy(),
        "name": canonical.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| canonical.to_string_lossy().to_string()),
        "branch": if detached { Value::Null } else { json!(branch_raw) },
        "detached": detached,
        "head": head,
        "dirty_count": dirty_count,
        "dirty": dirty,
        "size_bytes": du_bytes(&canonical),
        "git_bytes": du_bytes(&canonical.join(".git")),
        "branches": list_branches(&canonical),
        "remote_branches": list_remote_branches(&canonical),
        "remotes": list_remotes(&canonical),
        "worktrees": list_worktrees(&canonical),
        "stashes": list_stashes(&canonical),
    })
}

// -------------------------------------------------------------------- patterns

fn normalize_pattern(pattern: &str) -> String {
    let pat = pattern.trim();
    let pat = pat.strip_prefix("./").unwrap_or(pat);
    if let Some(stripped) = pat.strip_suffix('/') {
        if stripped.contains('/') {
            format!("{stripped}/**")
        } else {
            format!("**/{stripped}/**")
        }
    } else {
        pat.to_string()
    }
}

fn glob_match_bytes(pattern: &[u8], text: &[u8]) -> bool {
    fn go(
        p: &[u8],
        t: &[u8],
        pi: usize,
        ti: usize,
        memo: &mut HashMap<(usize, usize), bool>,
    ) -> bool {
        if let Some(&hit) = memo.get(&(pi, ti)) {
            return hit;
        }
        let result = if pi == p.len() {
            ti == t.len()
        } else {
            match p[pi] {
                b'*' => {
                    let double = pi + 1 < p.len() && p[pi + 1] == b'*';
                    let mut next = pi + if double { 2 } else { 1 };
                    if double && next < p.len() && p[next] == b'/' {
                        next += 1;
                    }
                    if double {
                        if go(p, t, next, ti, memo) {
                            true
                        } else {
                            let mut k = ti;
                            let mut ok = false;
                            while k < t.len() {
                                if go(p, t, next, k + 1, memo) {
                                    ok = true;
                                    break;
                                }
                                k += 1;
                            }
                            ok
                        }
                    } else if go(p, t, pi + 1, ti, memo) {
                        true
                    } else {
                        let mut k = ti;
                        let mut ok = false;
                        while k < t.len() && t[k] != b'/' {
                            if go(p, t, pi + 1, k + 1, memo) {
                                ok = true;
                                break;
                            }
                            k += 1;
                        }
                        ok
                    }
                }
                b'?' => ti < t.len() && t[ti] != b'/' && go(p, t, pi + 1, ti + 1, memo),
                c => ti < t.len() && t[ti] == c && go(p, t, pi + 1, ti + 1, memo),
            }
        };
        memo.insert((pi, ti), result);
        result
    }
    let mut memo = HashMap::new();
    go(pattern, text, 0, 0, &mut memo)
}

fn glob_match(pattern: &str, path: &str) -> bool {
    let pat = normalize_pattern(pattern);
    if pat.is_empty() {
        return false;
    }
    if !pat.contains('/') {
        let base = path.rsplit('/').next().unwrap_or(path);
        return glob_match_bytes(pat.as_bytes(), base.as_bytes());
    }
    glob_match_bytes(pat.as_bytes(), path.as_bytes())
}

fn parse_patterns(value: &Value, require: bool) -> Result<Vec<String>, String> {
    let mut raw: Vec<String> = match value.get("patterns") {
        Some(Value::Array(rows)) => rows
            .iter()
            .filter_map(|row| row.as_str().map(|s| s.to_string()))
            .collect(),
        Some(Value::String(text)) => text
            .lines()
            .flat_map(|line| line.split(','))
            .map(|s| s.to_string())
            .collect(),
        _ => Vec::new(),
    };
    raw = raw
        .into_iter()
        .map(|s| s.trim().trim_start_matches("./").to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if raw.is_empty() {
        if require {
            return Err("at least one prune pattern is required".to_string());
        }
        raw = default_patterns();
    }
    if raw.len() > MAX_PATTERNS {
        return Err(format!("too many patterns (max {MAX_PATTERNS})"));
    }
    for pat in &raw {
        if pat.len() > MAX_PATTERN_LEN {
            return Err(format!("pattern is too long (max {MAX_PATTERN_LEN} chars): {pat}"));
        }
        if pat.contains('\0') || pat.contains('\n') || pat.contains('\r') {
            return Err("pattern contains a control character".to_string());
        }
        if pat.starts_with('/') || pat.starts_with('~') || pat.contains('\\') {
            return Err(format!("pattern must be relative and use forward slashes: {pat}"));
        }
        if pat.split('/').any(|part| part == "..") || pat == "." {
            return Err(format!("pattern may not contain `..`: {pat}"));
        }
        if pat == ".git" || pat.starts_with(".git/") || pat.starts_with("**/.git") {
            return Err("patterns may not target .git".to_string());
        }
    }
    Ok(raw)
}

fn min_bytes_from(value: &Value) -> u64 {
    if let Some(bytes) = value.get("min_bytes").and_then(Value::as_u64) {
        return bytes;
    }
    if let Some(mb) = value.get("min_mb").and_then(Value::as_f64) {
        if mb.is_finite() && mb >= 0.0 {
            return (mb * 1024.0 * 1024.0).round() as u64;
        }
    }
    DEFAULT_MIN_BYTES
}

fn list_ignored_files(repo: &Path) -> Result<Vec<String>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
        ])
        .output()
        .map_err(|e| format!("git not available: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let mut files = Vec::new();
    for part in out.stdout.split(|b| *b == 0) {
        if part.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(part).to_string();
        if rel != ".git" && !rel.starts_with(".git/") {
            files.push(rel);
        }
    }
    Ok(files)
}

struct ScanResult {
    entries: Vec<(String, u64)>,
    total_bytes: u64,
    total_matches: usize,
    scanned: usize,
}

fn scan_ignored(
    repo: &Path,
    patterns: &[String],
    min_bytes: u64,
) -> Result<ScanResult, String> {
    let files = list_ignored_files(repo)?;
    let scanned = files.len();
    let mut entries = Vec::new();
    let mut total_bytes = 0u64;
    let mut total_matches = 0usize;
    for rel in files {
        if !patterns.iter().any(|pat| glob_match(pat, &rel)) {
            continue;
        }
        let path = repo.join(&rel);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() && !meta.file_type().is_symlink() {
            continue;
        }
        let bytes = meta.len();
        if bytes < min_bytes {
            continue;
        }
        total_matches += 1;
        total_bytes = total_bytes.saturating_add(bytes);
        entries.push((rel, bytes));
    }
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(ScanResult {
        entries,
        total_bytes,
        total_matches,
        scanned,
    })
}

fn remove_empty_parents(repo: &Path, start: &Path) {
    let mut current = start.to_path_buf();
    while current != repo && current.starts_with(repo) {
        if fs::remove_dir(&current).is_err() {
            break;
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => break,
        }
    }
}

fn prune_ignored(
    repo: &Path,
    patterns: &[String],
    min_bytes: u64,
) -> Result<(Vec<String>, u64, Vec<Value>, usize), String> {
    let scan = scan_ignored(repo, patterns, min_bytes)?;
    let mut removed = Vec::new();
    let mut freed = 0u64;
    let mut failed = Vec::new();
    for (rel, bytes) in &scan.entries {
        if rel.split('/').any(|seg| seg == ".." || seg == ".git") {
            failed.push(json!({"path": rel, "error": "unsafe path"}));
            continue;
        }
        let target = repo.join(rel);
        if !target.starts_with(repo) {
            failed.push(json!({"path": rel, "error": "outside repository"}));
            continue;
        }
        match fs::remove_file(&target) {
            Ok(()) => {
                removed.push(rel.clone());
                freed = freed.saturating_add(*bytes);
                if let Some(parent) = target.parent() {
                    remove_empty_parents(repo, parent);
                }
            }
            Err(e) => failed.push(json!({"path": rel, "error": e.to_string()})),
        }
    }
    Ok((removed, freed, failed, scan.total_matches))
}

// ---------------------------------------------------------------- git actions

fn validate_branch_name(branch: &str) -> Result<(), String> {
    if branch.is_empty()
        || branch.len() > 200
        || branch.starts_with('-')
        || branch.contains('\0')
        || branch.contains('\n')
        || branch.contains('\r')
    {
        return Err("invalid branch name".to_string());
    }
    let out = Command::new("git")
        .args(["check-ref-format", "--branch", branch])
        .output()
        .map_err(|e| format!("git not available: {e}"))?;
    if !out.status.success() {
        return Err(format!("invalid branch name: {branch}"));
    }
    Ok(())
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn validate_leaf(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || name == "."
        || name == ".."
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("worktree name must be 1-64 characters of [A-Za-z0-9._-]".to_string());
    }
    Ok(())
}

fn repo_slug(repo: &Path) -> String {
    repo.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".to_string())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

// --------------------------------------------------------------------- router

fn bad(message: impl Into<String>) -> Response {
    Response::json(400, &json!({"ok": false, "error": message.into()}))
}

fn parse_body(req: &Request) -> Result<Value, String> {
    serde_json::from_slice(&req.body).map_err(|e| format!("body is not JSON: {e}"))
}

fn ok_repo(repo: &Path, output: impl Into<String>) -> Response {
    Response::json(
        200,
        &json!({"ok": true, "output": output.into(), "repo": repo_json(repo)}),
    )
}

fn list_response(config: &Config) -> Response {
    let repos: Vec<Value> = discover_repos(config).iter().map(|p| repo_json(p)).collect();
    Response::json(
        200,
        &json!({
            "ok": true,
            "repos": repos,
            "defaults": {
                "prune_patterns": default_patterns(),
                "min_mb": DEFAULT_MIN_BYTES / (1024 * 1024),
            },
            "worktrees_dir": config.worktrees_dir.to_string_lossy(),
        }),
    )
}

pub fn handle(
    config: &Config,
    req: &Request,
    path: &str,
    _query: &HashMap<String, String>,
) -> Response {
    if !local_origin_ok(req) {
        return Response::json(
            403,
            &json!({"ok": false, "error": "cross-origin repository management is blocked"}),
        );
    }
    if (req.method == "GET" || req.method == "HEAD") && path == "/api/repos" {
        return list_response(config);
    }
    if req.method != "POST" {
        return Response::json(
            405,
            &json!({"ok": false, "error": "method not allowed"}),
        );
    }
    let body = match parse_body(req) {
        Ok(value) => value,
        Err(e) => return bad(e),
    };
    let repo = match resolve_repo(
        config,
        body.get("repo").and_then(Value::as_str).unwrap_or(""),
    ) {
        Ok(repo) => repo,
        Err(e) => return bad(e),
    };
    let repo_str = repo.to_string_lossy().to_string();

    match path {
        "/api/repos/fetch" => match git(&repo, &["fetch", "--all", "--prune"]) {
            Ok(out) => {
                let output = if out.is_empty() {
                    "Fetched all remotes; nothing new.".to_string()
                } else {
                    out
                };
                ok_repo(&repo, output)
            }
            Err(e) => bad(e),
        },
        "/api/repos/branches" => {
            let action = body.get("action").and_then(Value::as_str).unwrap_or("");
            let branch = body.get("branch").and_then(Value::as_str).unwrap_or("");
            if let Err(e) = validate_branch_name(branch) {
                return bad(e);
            }
            let mut output: String;
            match action {
                "switch" => {
                    let mut stashed = false;
                    if body.get("stash").and_then(Value::as_bool).unwrap_or(false) {
                        let (dirty, _) = git_status(&repo);
                        if dirty > 0 {
                            let message = format!("freebuff2 board: before switching to {branch}");
                            if let Err(e) =
                                git(&repo, &["stash", "push", "-u", "-m", &message])
                            {
                                return bad(format!("could not stash dirty changes: {e}"));
                            }
                            stashed = true;
                        }
                    }
                    match git(&repo, &["switch", branch]) {
                        Ok(out) => {
                            output = if out.is_empty() {
                                format!("Switched to {branch}.")
                            } else {
                                out
                            };
                            if stashed {
                                output.push_str("\nDirty changes were saved to the stash.");
                            }
                        }
                        Err(e) => {
                            return bad(if stashed {
                                format!("{e}\n(Dirty changes were left in the stash.)")
                            } else {
                                e
                            });
                        }
                    }
                }
                "create" => match git(&repo, &["switch", "-c", branch]) {
                    Ok(out) => {
                        output = if out.is_empty() {
                            format!("Created and switched to {branch}.")
                        } else {
                            out
                        };
                    }
                    Err(e) => return bad(e),
                },
                "delete" => match git(&repo, &["branch", "-d", branch]) {
                    Ok(out) => {
                        output = if out.is_empty() {
                            format!("Deleted branch {branch}.")
                        } else {
                            out
                        };
                    }
                    Err(e) => return bad(e),
                },
                _ => return bad("action must be switch, create, or delete"),
            }
            ok_repo(&repo, output)
        }
        "/api/repos/stash" => {
            let action = body.get("action").and_then(Value::as_str).unwrap_or("");
            let index = body
                .get("index")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                })
                .unwrap_or(0);
            let selector = format!("stash@{{{index}}}");
            let args: Vec<&str> = match action {
                "push" => vec!["stash", "push", "-u", "-m", "freebuff2 board stash"],
                "pop" => vec!["stash", "pop", &selector],
                "apply" => vec!["stash", "apply", &selector],
                "drop" => vec!["stash", "drop", &selector],
                _ => return bad("action must be push, pop, apply, or drop"),
            };
            match git(&repo, &args) {
                Ok(out) => {
                    let output = if out.is_empty() {
                        match action {
                            "push" => "No local changes to stash.".to_string(),
                            "pop" => "Popped stash.".to_string(),
                            "apply" => "Applied stash.".to_string(),
                            "drop" => "Dropped stash.".to_string(),
                            _ => "Done.".to_string(),
                        }
                    } else {
                        out
                    };
                    ok_repo(&repo, output)
                }
                Err(e) => bad(e),
            }
        }
        "/api/repos/scan" => {
            let patterns = match parse_patterns(&body, false) {
                Ok(p) => p,
                Err(e) => return bad(e),
            };
            let min_bytes = min_bytes_from(&body);
            match scan_ignored(&repo, &patterns, min_bytes) {
                Ok(scan) => {
                    let shown = scan.entries.len().min(MAX_SCAN_ROWS);
                    let files: Vec<Value> = scan.entries[..shown]
                        .iter()
                        .map(|(path, bytes)| json!({"path": path, "bytes": bytes}))
                        .collect();
                    Response::json(
                        200,
                        &json!({
                            "ok": true,
                            "repo": repo_str,
                            "patterns": patterns,
                            "min_bytes": min_bytes,
                            "scanned": scan.scanned,
                            "total_matches": scan.total_matches,
                            "total_bytes": scan.total_bytes,
                            "truncated": scan.total_matches > shown,
                            "files": files,
                        }),
                    )
                }
                Err(e) => bad(e),
            }
        }
        "/api/repos/prune" => {
            let patterns = match parse_patterns(&body, true) {
                Ok(p) => p,
                Err(e) => return bad(e),
            };
            if !body.get("confirm").and_then(Value::as_bool).unwrap_or(false) {
                return bad("prune requires confirm=true");
            }
            let min_bytes = min_bytes_from(&body);
            match prune_ignored(&repo, &patterns, min_bytes) {
                Ok((removed, freed, failed, matched)) => Response::json(
                    200,
                    &json!({
                        "ok": true,
                        "output": format!(
                            "Removed {} of {} matching ignored file(s), freed {} bytes{}.",
                            removed.len(),
                            matched,
                            freed,
                            if failed.is_empty() { String::new() } else { format!(", {} failed", failed.len()) }
                        ),
                        "repo": repo_json(&repo),
                        "patterns": patterns,
                        "min_bytes": min_bytes,
                        "removed": removed,
                        "bytes_freed": freed,
                        "failed": failed,
                    }),
                ),
                Err(e) => bad(e),
            }
        }
        "/api/repos/worktrees" => {
            let action = body.get("action").and_then(Value::as_str).unwrap_or("");
            let output = match action {
                "add" => {
                    let name = body.get("name").and_then(Value::as_str).unwrap_or("");
                    let branch = body.get("branch").and_then(Value::as_str).unwrap_or("");
                    if let Err(e) = validate_leaf(name) {
                        return bad(e);
                    }
                    if let Err(e) = validate_branch_name(branch) {
                        return bad(e);
                    }
                    let path = config.worktrees_dir.join(repo_slug(&repo)).join(name);
                    if path.exists() {
                        return bad(format!("worktree path already exists: {}", path.display()));
                    }
                    if let Some(parent) = path.parent() {
                        if let Err(e) = fs::create_dir_all(parent) {
                            return bad(format!("cannot create worktrees dir: {e}"));
                        }
                    }
                    let path_str = path.to_string_lossy().to_string();
                    let args: Vec<&str> = if branch_exists(&repo, branch) {
                        vec!["worktree", "add", &path_str, branch]
                    } else {
                        vec!["worktree", "add", "-b", branch, &path_str]
                    };
                    match git(&repo, &args) {
                        Ok(out) => {
                            if out.is_empty() {
                                format!("Added worktree {name} on {branch}.")
                            } else {
                                out
                            }
                        }
                        Err(e) => return bad(e),
                    }
                }
                "remove" => {
                    let wanted = body.get("path").and_then(Value::as_str).unwrap_or("");
                    let repo_canonical =
                        fs::canonicalize(&repo).unwrap_or_else(|_| repo.clone());
                    let mut target: Option<String> = None;
                    for block in worktree_blocks(&repo) {
                        let Some(path) = block
                            .iter()
                            .find(|(k, _)| k == "worktree")
                            .map(|(_, v)| v.clone())
                        else {
                            continue;
                        };
                        let candidate = PathBuf::from(&path);
                        let canonical = fs::canonicalize(&candidate).unwrap_or(candidate);
                        if (path == wanted || canonical.to_string_lossy() == wanted)
                            && canonical != repo_canonical
                        {
                            target = Some(path);
                            break;
                        }
                    }
                    let Some(target) = target else {
                        return bad("worktree not found (or refusing to remove the main worktree)");
                    };
                    match git(&repo, &["worktree", "remove", &target]) {
                        Ok(out) => {
                            if out.is_empty() {
                                "Removed worktree.".to_string()
                            } else {
                                out
                            }
                        }
                        Err(e) => return bad(e),
                    }
                }
                "prune" => match git(&repo, &["worktree", "prune"]) {
                    Ok(out) => {
                        if out.is_empty() {
                            "Pruned stale worktree metadata.".to_string()
                        } else {
                            out
                        }
                    }
                    Err(e) => return bad(e),
                },
                _ => return bad("action must be add, remove, or prune"),
            };
            ok_repo(&repo, output)
        }
        _ => Response::json(404, &json!({"ok": false, "error": "unknown repository action"})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_git(dir: &Path, args: &[&str]) -> String {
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
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn req(method: &str, target: &str, body: Value) -> Request {
        Request {
            method: method.to_string(),
            target: target.to_string(),
            headers: HashMap::from([("content-type".to_string(), "application/json".to_string())]),
            body: serde_json::to_vec(&body).unwrap(),
        }
    }

    fn get_req(target: &str) -> Request {
        Request {
            method: "GET".to_string(),
            target: target.to_string(),
            headers: HashMap::new(),
            body: Vec::new(),
        }
    }

    fn call(config: &Config, request: Request, path: &str) -> (u16, Value) {
        let resp = handle(config, &request, path, &HashMap::new());
        let value: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
        (resp.status, value)
    }

    #[test]
    fn glob_patterns_match_paths_and_basenames() {
        assert!(glob_match("target/**", "target/debug/app"));
        assert!(glob_match("crates/**/target/**", "crates/ipfs-core/target/x"));
        assert!(glob_match("*.iso", "publish/iso/image.iso"));
        assert!(glob_match("publish/work/", "publish/work/site/index.html"));
        assert!(!glob_match("publish/work/**", "publish/latest.json"));
        assert!(!glob_match("target/**", "other/target/x"));
    }

    #[test]
    fn manages_repos_branches_stashes_worktrees_and_pruning() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = std::env::temp_dir().join(format!(
            "freebuff2-repos-{}-{stamp}",
            std::process::id()
        ));
        let repo = tmp.join("repo");
        fs::create_dir_all(&repo).unwrap();
        run_git(&repo, &["init", "-b", "main"]);
        run_git(&repo, &["config", "user.email", "test@example.com"]);
        run_git(&repo, &["config", "user.name", "Test"]);
        fs::write(repo.join(".gitignore"), "ignored/\n*.tmp\n").unwrap();
        fs::write(repo.join("keep.txt"), vec![b'k'; 5000]).unwrap();
        run_git(&repo, &["add", ".gitignore", "keep.txt"]);
        run_git(&repo, &["commit", "-m", "init"]);
        fs::create_dir_all(repo.join("ignored")).unwrap();
        fs::write(repo.join("ignored/big.bin"), vec![b'x'; 4096]).unwrap();
        fs::write(repo.join("small.tmp"), vec![b'y'; 10]).unwrap();
        let worktrees_dir = tmp.join("worktrees");
        let config = Config {
            mode: crate::Mode::Serve,
            assets_dir: tmp.join("assets"),
            state_dir: None,
            repos_dirs: vec![repo.clone()],
            worktrees_dir: worktrees_dir.clone(),
        };
        let repo_str = fs::canonicalize(&repo).unwrap().to_string_lossy().to_string();

        let (status, list) = call(&config, get_req("/api/repos"), "/api/repos");
        assert_eq!(status, 200);
        assert_eq!(list["repos"].as_array().unwrap().len(), 1);
        assert_eq!(list["repos"][0]["name"], "repo");
        assert_eq!(list["repos"][0]["branch"], "main");
        assert_eq!(list["repos"][0]["worktrees"].as_array().unwrap().len(), 1);

        let (status, scan) = call(
            &config,
            req(
                "POST",
                "/api/repos/scan",
                json!({"repo": repo_str, "patterns": ["ignored/**", "*.tmp"], "min_bytes": 100}),
            ),
            "/api/repos/scan",
        );
        assert_eq!(status, 200);
        let files = scan["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["path"], "ignored/big.bin");
        assert_eq!(scan["total_bytes"], 4096);

        let (status, pruned) = call(
            &config,
            req(
                "POST",
                "/api/repos/prune",
                json!({"repo": repo_str, "patterns": ["ignored/**", "*.tmp"], "min_bytes": 100, "confirm": true}),
            ),
            "/api/repos/prune",
        );
        assert_eq!(status, 200);
        assert_eq!(pruned["removed"].as_array().unwrap().len(), 1);
        assert!(!repo.join("ignored/big.bin").exists());
        assert!(repo.join("keep.txt").exists());
        assert!(repo.join("small.tmp").exists());

        let (status, created) = call(
            &config,
            req(
                "POST",
                "/api/repos/branches",
                json!({"repo": repo_str, "action": "create", "branch": "topic"}),
            ),
            "/api/repos/branches",
        );
        assert_eq!(status, 200);
        assert!(created["repo"]["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "topic" && b["current"] == true));
        let (status, _) = call(
            &config,
            req(
                "POST",
                "/api/repos/branches",
                json!({"repo": repo_str, "action": "switch", "branch": "main"}),
            ),
            "/api/repos/branches",
        );
        assert_eq!(status, 200);
        let (status, deleted) = call(
            &config,
            req(
                "POST",
                "/api/repos/branches",
                json!({"repo": repo_str, "action": "delete", "branch": "topic"}),
            ),
            "/api/repos/branches",
        );
        assert_eq!(status, 200);
        assert!(!deleted["repo"]["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "topic"));

        // Dirty changes can be stashed before switching and popped afterwards.
        fs::write(repo.join("keep.txt"), vec![b'z'; 10]).unwrap();
        let (status, pushed) = call(
            &config,
            req(
                "POST",
                "/api/repos/stash",
                json!({"repo": repo_str, "action": "push"}),
            ),
            "/api/repos/stash",
        );
        assert_eq!(status, 200);
        assert_eq!(pushed["repo"]["dirty_count"], 0);
        assert_eq!(pushed["repo"]["stashes"].as_array().unwrap().len(), 1);
        let (status, popped) = call(
            &config,
            req(
                "POST",
                "/api/repos/stash",
                json!({"repo": repo_str, "action": "pop", "index": 0}),
            ),
            "/api/repos/stash",
        );
        assert_eq!(status, 200);
        assert_eq!(popped["repo"]["dirty_count"], 1);
        run_git(&repo, &["checkout", "--", "keep.txt"]);

        let (status, added) = call(
            &config,
            req(
                "POST",
                "/api/repos/worktrees",
                json!({"repo": repo_str, "action": "add", "name": "wt-one", "branch": "feature"}),
            ),
            "/api/repos/worktrees",
        );
        assert_eq!(status, 200);
        let wt_path = worktrees_dir.join("repo").join("wt-one");
        assert!(wt_path.exists());
        assert!(added["repo"]["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["branch"] == "feature"));
        let (status, removed) = call(
            &config,
            req(
                "POST",
                "/api/repos/worktrees",
                json!({"repo": repo_str, "action": "remove", "path": wt_path.to_string_lossy()}),
            ),
            "/api/repos/worktrees",
        );
        assert_eq!(status, 200);
        assert!(!wt_path.exists());
        assert_eq!(removed["repo"]["worktrees"].as_array().unwrap().len(), 1);

        let (status, _) = call(
            &config,
            req(
                "POST",
                "/api/repos/worktrees",
                json!({"repo": repo_str, "action": "prune"}),
            ),
            "/api/repos/worktrees",
        );
        assert_eq!(status, 200);

        // Cross-origin mutations are refused.
        let mut evil = req(
            "POST",
            "/api/repos/fetch",
            json!({"repo": repo_str}),
        );
        evil.headers.insert("origin".to_string(), "https://evil.example".to_string());
        evil.headers.insert("host".to_string(), "127.0.0.1:8788".to_string());
        let resp = handle(&config, &evil, "/api/repos/fetch", &HashMap::new());
        assert_eq!(resp.status, 403);

        let _ = fs::remove_dir_all(&tmp);
    }
}
