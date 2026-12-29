//! cf-client — small Cloudflare v4 API client.
//!
//! The endpoint paths, asset manifest hash, upload metadata and multipart
//! shape mirror the revived Rust `wrangler-legacy` fork
//! (`/home/mdupont/projects/fast/wrangler-legacy`). The library is pure Rust
//! with no network or OS dependency, so the same code builds natively and as
//! `wasm32-unknown-unknown`.
//!
//! The offline selftest is the single check specification: the CLI runs it,
//! the gui2proof target runs it, and `emit-tests` writes Rust integration
//! tests from the same list.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

pub const DEFAULT_API_BASE: &str = "https://api.cloudflare.com/client/v4";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Cloudflare v4 API base. `CF_API_BASE_URL` overrides production.
pub fn api_base() -> String {
    match std::env::var("CF_API_BASE_URL") {
        Ok(v) if !v.trim().is_empty() => v.trim_end_matches('/').to_string(),
        _ => DEFAULT_API_BASE.to_string(),
    }
}

pub fn request_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

pub fn auth_header(token: &str) -> String {
    format!("Authorization: Bearer {}", token)
}

// ---------------------------------------------------------------- endpoints

/// `GET /accounts/{account}/workers/scripts`
pub fn list_workers_path(account_id: &str) -> String {
    format!("/accounts/{}/workers/scripts", account_id)
}

/// `GET /accounts/{account}/workers/scripts/{script}/content`
pub fn script_content_path(account_id: &str, script: &str) -> String {
    format!("/accounts/{}/workers/scripts/{}/content", account_id, script)
}

/// `PUT /accounts/{account}/workers/scripts/{script}`
pub fn script_upload_path(account_id: &str, script: &str) -> String {
    format!("/accounts/{}/workers/scripts/{}", account_id, script)
}

/// `POST /accounts/{account}/workers/scripts/{script}/assets-upload-session`
pub fn assets_upload_session_path(account_id: &str, script: &str) -> String {
    format!(
        "/accounts/{}/workers/scripts/{}/assets-upload-session",
        account_id, script
    )
}

/// `POST /accounts/{account}/workers/assets/upload?base64=true`
pub fn assets_upload_path(account_id: &str) -> String {
    format!("/accounts/{}/workers/assets/upload?base64=true", account_id)
}

/// `POST /accounts/{account}/workers/scripts/{script}/subdomain`
pub fn subdomain_path(account_id: &str, script: &str) -> String {
    format!(
        "/accounts/{}/workers/scripts/{}/subdomain",
        account_id, script
    )
}

// ---------------------------------------------------------------- GitHub Actions API

pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";

/// GitHub REST API base. `GITHUB_API_BASE_URL` overrides production.
pub fn github_api_base() -> String {
    match std::env::var("GITHUB_API_BASE_URL") {
        Ok(v) if !v.trim().is_empty() => v.trim_end_matches('/').to_string(),
        _ => DEFAULT_GITHUB_API_BASE.to_string(),
    }
}

/// `POST /repos/{owner}/{repo}/actions/workflows/{workflow}/dispatches`
pub fn gh_dispatch_path(owner: &str, repo: &str, workflow: &str) -> String {
    format!("/repos/{owner}/{repo}/actions/workflows/{workflow}/dispatches")
}

/// `GET /repos/{owner}/{repo}/actions/workflows/{workflow}/runs` filtered to
/// workflow_dispatch runs on one branch, newest first.
pub fn gh_runs_path(owner: &str, repo: &str, workflow: &str, branch: &str) -> String {
    format!(
        "/repos/{owner}/{repo}/actions/workflows/{workflow}/runs?event=workflow_dispatch&branch={branch}&per_page=10"
    )
}

/// `GET /repos/{owner}/{repo}/actions/runs/{run_id}`
pub fn gh_run_path(owner: &str, repo: &str, run_id: u64) -> String {
    format!("/repos/{owner}/{repo}/actions/runs/{run_id}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GhRun {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub head_branch: String,
}

fn parse_gh_run_value(v: &serde_json::Value) -> Result<GhRun, String> {
    let id = v
        .get("id")
        .and_then(|x| x.as_u64())
        .ok_or("GitHub run has no numeric id")?;
    Ok(GhRun {
        id,
        name: v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        status: v.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        conclusion: v.get("conclusion").and_then(|x| x.as_str()).map(str::to_string),
        html_url: v.get("html_url").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        created_at: v.get("created_at").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        updated_at: v.get("updated_at").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        event: v.get("event").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        head_branch: v.get("head_branch").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    })
}

pub fn parse_gh_run(text: &str) -> Result<GhRun, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid GitHub JSON: {e}"))?;
    if value.get("id").is_none() {
        if let Some(msg) = value.get("message").and_then(|m| m.as_str()) {
            return Err(format!("GitHub API error: {msg}"));
        }
    }
    parse_gh_run_value(&value)
}

pub fn parse_gh_runs(text: &str) -> Result<Vec<GhRun>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid GitHub JSON: {e}"))?;
    let runs = value
        .get("workflow_runs")
        .and_then(|v| v.as_array())
        .ok_or("GitHub runs response has no workflow_runs array")?;
    runs.iter().map(parse_gh_run_value).collect()
}

/// Pick the first workflow run that was not in the snapshot taken before a
/// dispatch. This finds the run a dispatch created without comparing clocks.
pub fn first_new_run(before: &[u64], runs: &[GhRun]) -> Option<GhRun> {
    runs.iter().find(|r| !before.contains(&r.id)).cloned()
}

/// Parse `owner/repo` or a GitHub remote URL into `(owner, repo)`.
pub fn parse_repo_spec(spec: &str) -> Option<(String, String)> {
    let s = spec.trim().trim_end_matches('/').trim_end_matches(".git");
    let rest = if let Some(r) = s.strip_prefix("https://github.com/") {
        r
    } else if let Some(r) = s.strip_prefix("http://github.com/") {
        r
    } else if let Some(r) = s.strip_prefix("git@github.com:") {
        r
    } else if let Some(r) = s.strip_prefix("ssh://git@github.com/") {
        r
    } else {
        s
    };
    let mut parts = rest.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if parts.next().is_some() || owner.is_empty() || repo.is_empty() {
        return None;
    }
    let safe = |p: &str| p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !safe(owner) || !safe(repo) {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}


// ---------------------------------------------------------------- responses

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerSummary {
    pub name: String,
    #[serde(default)]
    pub etag: String,
    #[serde(default)]
    pub modified_on: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migration_tag: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct ApiEnvelope<T> {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    result: Option<T>,
    #[serde(default)]
    errors: Vec<ApiError>,
}

#[derive(Debug, Clone, Deserialize)]
struct ApiError {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

/// Parse a Cloudflare workers list response. Accepts either the full
/// `{success, result, errors}` envelope or a bare array of scripts.
/// Cloudflare names the script field `id` in this endpoint; some responses
/// use `name`, so both are accepted.
pub fn parse_workers_list(text: &str) -> Result<Vec<WorkerSummary>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    if let Some(arr) = value.as_array() {
        return Ok(parse_worker_items(arr));
    }
    let env: ApiEnvelope<Vec<serde_json::Value>> =
        serde_json::from_value(value.clone()).map_err(|e| format!("invalid envelope: {e}"))?;
    if !env.success {
        let msg = env
            .errors
            .iter()
            .map(|e| format!("code {}: {}", e.code, e.message))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(if msg.is_empty() {
            "API returned success=false".to_string()
        } else {
            msg
        });
    }
    Ok(parse_worker_items(&env.result.unwrap_or_default()))
}

fn parse_worker_items(items: &[serde_json::Value]) -> Vec<WorkerSummary> {
    items
        .iter()
        .filter_map(|item| {
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .or_else(|| item.get("id").and_then(|v| v.as_str()))?
                .to_string();
            Some(WorkerSummary {
                name,
                etag: item.get("etag").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                modified_on: item
                    .get("modified_on")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                migration_tag: item
                    .get("migration_tag")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            })
        })
        .collect()
}

// ---------------------------------------------------------------- assets

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetEntry {
    pub hash: String,
    pub size: u64,
}

/// Cloudflare direct-upload hash: first 16 bytes of SHA-256(bytes + extension),
/// lowercase hex (32 characters). Matches the revived wrangler-legacy fork.
pub fn asset_hash(bytes: &[u8], extension: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.update(extension.as_bytes());
    let digest = hasher.finalize();
    digest[..16]
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// Build a direct-upload manifest from `(path, bytes)` pairs. Keys are
/// absolute-style paths (`/index.html`); the extension of each path is mixed
/// into the hash.
pub fn build_manifest(files: &[(String, Vec<u8>)]) -> BTreeMap<String, AssetEntry> {
    let mut manifest = BTreeMap::new();
    for (path, bytes) in files {
        let key = if path.starts_with('/') {
            path.clone()
        } else {
            format!("/{}", path)
        };
        let extension = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        manifest.insert(
            key,
            AssetEntry {
                hash: asset_hash(bytes, extension),
                size: bytes.len() as u64,
            },
        );
    }
    manifest
}

/// Walk a directory and build the same manifest. Every regular file is
/// included, matching wrangler-legacy (`standard_filters(false)`).
pub fn build_manifest_dir(dir: &Path) -> Result<BTreeMap<String, AssetEntry>, String> {
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    Ok(build_manifest(&files))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let path: PathBuf = entry.path();
        let meta = std::fs::metadata(&path).map_err(|e| format!("stat {}: {e}", path.display()))?;
        if meta.is_dir() {
            walk(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("relative path: {e}"))?;
            let key = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
            let bytes = std::fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
            out.push((key, bytes));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- upload form

/// Script metadata for a module Worker upload. `assets_jwt` is the completion
/// JWT from the assets upload session; omit it when there are no assets.
pub fn upload_metadata(main_module: &str, compatibility_date: &str, assets_jwt: Option<&str>) -> String {
    let mut obj = serde_json::json!({
        "main_module": main_module,
        "compatibility_date": compatibility_date,
    });
    if let Some(jwt) = assets_jwt {
        obj["assets"] = serde_json::json!({ "jwt": jwt });
    }
    obj.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartUpload {
    pub content_type: String,
    pub body: Vec<u8>,
}

/// Build the `PUT .../workers/scripts/{name}` multipart body that
/// wrangler-legacy and cf-fleet use: `metadata` JSON part plus one module
/// part. `.wasm` modules get the compiled-module content type.
pub fn build_upload_form(
    script_name: &str,
    main_module: &str,
    module_bytes: &[u8],
    compatibility_date: &str,
    assets_jwt: Option<&str>,
    boundary: &str,
) -> MultipartUpload {
    let metadata = upload_metadata(main_module, compatibility_date, assets_jwt);
    let module_type = if main_module.ends_with(".wasm") {
        "application/wasm"
    } else {
        "application/javascript+module"
    };
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"metadata\"\r\nContent-Type: application/json\r\n\r\n{metadata}\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{main_module}\"; filename=\"{script_name}\"\r\nContent-Type: {module_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(module_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    MultipartUpload {
        content_type: format!("multipart/form-data; boundary={boundary}"),
        body,
    }
}

// ---------------------------------------------------------------- selftest

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelftestCheck {
    pub id: String,
    pub what: String,
    pub passed: bool,
    pub evidence: String,
}

fn check(id: &str, what: &str, passed: bool, evidence: &str) -> SelftestCheck {
    SelftestCheck {
        id: id.to_string(),
        what: what.to_string(),
        passed,
        evidence: evidence.chars().take(240).collect(),
    }
}

/// Offline checks for the client. This list is the test specification: the
/// CLI runs it, gui2proof turns it into proof checks, and `emit-tests` writes
/// one Rust integration test per entry.
pub fn selftest() -> Vec<SelftestCheck> {
    let mut out = Vec::new();

    let list_url = request_url(DEFAULT_API_BASE, &list_workers_path("acct123"));
    out.push(check(
        "endpoint_list_workers",
        "workers list URL matches the Cloudflare v4 path wrangler-legacy uses",
        list_url == "https://api.cloudflare.com/client/v4/accounts/acct123/workers/scripts",
        &list_url,
    ));

    let upload = request_url(
        "https://api.cloudflare.com/client/v4/",
        &script_upload_path("acct123", "my-worker"),
    );
    out.push(check(
        "endpoint_script_upload",
        "script upload URL trims base slash and carries account + script name",
        upload == "https://api.cloudflare.com/client/v4/accounts/acct123/workers/scripts/my-worker",
        &upload,
    ));

    let content = script_content_path("acct123", "my-worker");
    out.push(check(
        "endpoint_script_content",
        "script content path carries account and script name",
        content == "/accounts/acct123/workers/scripts/my-worker/content",
        &content,
    ));

    let assets_session = assets_upload_session_path("acct123", "my-worker");
    out.push(check(
        "endpoint_assets_session",
        "assets upload session path matches the wrangler-legacy fork",
        assets_session == "/accounts/acct123/workers/scripts/my-worker/assets-upload-session",
        &assets_session,
    ));

    let assets_upload = assets_upload_path("acct123");
    out.push(check(
        "endpoint_assets_upload",
        "assets bucket upload path carries base64=true",
        assets_upload == "/accounts/acct123/workers/assets/upload?base64=true",
        &assets_upload,
    ));

    let hdr = auth_header("tok_test");
    out.push(check(
        "auth_header_format",
        "bearer authorization header has the Cloudflare format",
        hdr == "Authorization: Bearer tok_test",
        "Authorization: Bearer <redacted>",
    ));

    let list_sample = r#"{"success":true,"result":[{"id":"api","etag":"abc","modified_on":"2026-12-21T00:00:00Z"},{"id":"chat","etag":"def","modified_on":"2026-12-22T00:00:00Z"}],"errors":[]}"#;
    let workers = parse_workers_list(list_sample);
    let parsed_ok = workers
        .as_ref()
        .map(|w| w.len() == 2 && w[0].name == "api" && w[1].etag == "def")
        .unwrap_or(false);
    out.push(check(
        "parse_workers_list",
        "workers list envelope parses name, etag and modified_on",
        parsed_ok,
        &format!("workers={:?}", workers.map(|w| w.len()).unwrap_or(0)),
    ));

    let err_sample = r#"{"success":false,"result":null,"errors":[{"code":10000,"message":"Authentication error"}]}"#;
    let err = parse_workers_list(err_sample);
    out.push(check(
        "parse_workers_error",
        "API error envelope becomes an error that names code and message",
        err.as_ref()
            .map(|_| false)
            .unwrap_or_else(|e| e.contains("10000") && e.contains("Authentication error")),
        &err.err().unwrap_or_else(|| "no error".into()),
    ));

    let vectors = [
        ("hello", "txt", "6557d84ac976d6185b43efbc8df3d80c"),
        ("<h1>hi</h1>", "html", "1a27371965b24ea67226cd8b4483e389"),
        ("", "js", "16cedf80ade01c62bdd1ae931d049233"),
    ];
    let mut vectors_ok = true;
    let mut got = Vec::new();
    for (data, ext, want) in vectors {
        let actual = asset_hash(data.as_bytes(), ext);
        if actual != want {
            vectors_ok = false;
        }
        got.push(format!("{}={}", ext, actual));
    }
    out.push(check(
        "manifest_hash_vectors",
        "asset hash is the first 16 bytes of SHA-256(bytes + extension)",
        vectors_ok,
        &got.join(" "),
    ));

    let manifest = build_manifest(&[
        ("index.html".into(), b"<h1>hi</h1>".to_vec()),
        ("/app.js".into(), b"hello".to_vec()),
    ]);
    let manifest_ok = manifest.len() == 2
        && manifest.get("/index.html").map(|e| e.hash.as_str()) == Some("1a27371965b24ea67226cd8b4483e389")
        && manifest.get("/app.js").map(|e| e.size) == Some(5);
    out.push(check(
        "manifest_keys",
        "manifest keys start with a slash and carry hash + size",
        manifest_ok,
        &format!("keys={:?}", manifest.keys().collect::<Vec<_>>()),
    ));

    let meta = upload_metadata("index.js", "2026-01-01", Some("jwt123"));
    let meta_value: serde_json::Value = serde_json::from_str(&meta).unwrap_or_default();
    let meta_ok = meta_value["main_module"] == "index.js"
        && meta_value["compatibility_date"] == "2026-01-01"
        && meta_value["assets"]["jwt"] == "jwt123";
    out.push(check(
        "upload_metadata_assets_jwt",
        "upload metadata carries main_module, compatibility_date and the assets JWT",
        meta_ok,
        &meta,
    ));

    let meta_no_assets = upload_metadata("index.js", "2026-01-01", None);
    let no_assets_ok = !meta_no_assets.contains("\"assets\"");
    out.push(check(
        "upload_metadata_no_assets",
        "upload metadata omits the assets block when there is no JWT",
        no_assets_ok,
        &meta_no_assets,
    ));

    let form = build_upload_form(
        "my-worker",
        "index.js",
        b"export default {}",
        "2026-01-01",
        None,
        "----cf-client-test",
    );
    let text = String::from_utf8_lossy(&form.body);
    let form_ok = text.contains("name=\"metadata\"")
        && text.contains("name=\"index.js\"; filename=\"my-worker\"")
        && text.contains("application/javascript+module")
        && text.contains("export default {}")
        && text.ends_with("--\r\n")
        && form.content_type == "multipart/form-data; boundary=----cf-client-test";
    out.push(check(
        "multipart_upload_form",
        "upload form names metadata and module parts with the worker script filename",
        form_ok,
        &format!("bytes={} type={}", form.body.len(), form.content_type),
    ));

    let wasm_form = build_upload_form(
        "my-worker",
        "worker_bg.wasm",
        b"\0asm",
        "2026-01-01",
        Some("jwt123"),
        "----cf-client-test",
    );
    let wasm_text = String::from_utf8_lossy(&wasm_form.body);
    let wasm_ok = wasm_text.contains("application/wasm") && wasm_text.contains("\"jwt\":\"jwt123\"");
    out.push(check(
        "multipart_wasm_module",
        "wasm modules use the compiled-module content type and keep the assets JWT",
        wasm_ok,
        &format!("bytes={}", wasm_form.body.len()),
    ));

    let sub = subdomain_path("acct123", "my-worker");
    out.push(check(
        "endpoint_subdomain",
        "subdomain path matches the cf-fleet/wrangler path",
        sub == "/accounts/acct123/workers/scripts/my-worker/subdomain",
        &sub,
    ));

    let encoded = b64_encode(b"hello");
    out.push(check(
        "base64_encode",
        "asset upload encodes bytes as standard base64",
        encoded == "aGVsbG8=",
        &encoded,
    ));

    let assets_form = assets_upload_form(
        "----cf-client-test",
        &[("abc123", "text/plain", b"hello")],
    );
    let assets_text = String::from_utf8_lossy(&assets_form.body);
    out.push(check(
        "multipart_assets_upload",
        "assets bucket parts use the hash as name, the mime type and base64 text",
        assets_text.contains("name=\"abc123\"; filename=\"abc123\"")
            && assets_text.contains("Content-Type: text/plain")
            && assets_text.contains("aGVsbG8="),
        &format!("bytes={} type={}", assets_form.body.len(), assets_form.content_type),
    ));

    let meta = script_metadata_json(
        "./worker.js",
        "2026-01-01",
        &[serde_json::json!({"type":"assets","name":"ASSETS"})],
        Some(&serde_json::json!({"old_tag":null,"new_tag":"v1","steps":[{"new_sqlite_classes":["Room"]}]})),
        &[("KANT_COMMIT".to_string(), "abc123".to_string())],
        Some("jwt123"),
    );
    let meta_ok = meta.contains("\"main_module\":\"./worker.js\"")
        && meta.contains("\"type\":\"assets\"")
        && meta.contains("\"new_sqlite_classes\":[\"Room\"]")
        && meta.contains("\"type\":\"plain_text\"")
        && meta.contains("\"jwt\":\"jwt123\"");
    out.push(check(
        "script_metadata_bindings",
        "script metadata carries modules, bindings, migrations, vars and assets jwt",
        meta_ok,
        &meta,
    ));

    let modules = collect_modules_str(
        "./worker.js",
        &[
            ("./worker.js".to_string(), "application/javascript+module".to_string()),
            ("./relay.js".to_string(), "application/javascript+module".to_string()),
            ("./ipfs.wasm".to_string(), "application/wasm".to_string()),
        ],
    );
    out.push(check(
        "collect_modules_main",
        "module list keeps the main module first and includes wasm compiled modules",
        modules[0].0 == "./worker.js" && modules.len() == 3 && modules[2].1 == "application/wasm",
        &format!("n={}", modules.len()),
    ));

    let dispatch_path = gh_dispatch_path("jmikedupont2", "freebuff2", "cloudflare.yml");
    out.push(check(
        "gh_endpoint_dispatch",
        "GitHub workflow dispatch path matches the Actions REST API",
        dispatch_path == "/repos/jmikedupont2/freebuff2/actions/workflows/cloudflare.yml/dispatches",
        &dispatch_path,
    ));

    let runs_path = gh_runs_path("jmikedupont2", "freebuff2", "cloudflare.yml", "main");
    out.push(check(
        "gh_endpoint_runs",
        "GitHub workflow runs path filters workflow_dispatch runs on the branch",
        runs_path
            == "/repos/jmikedupont2/freebuff2/actions/workflows/cloudflare.yml/runs?event=workflow_dispatch&branch=main&per_page=10",
        &runs_path,
    ));

    let run_path = gh_run_path("jmikedupont2", "freebuff2", 12345);
    out.push(check(
        "gh_endpoint_run",
        "GitHub single run path carries owner, repo and run id",
        run_path == "/repos/jmikedupont2/freebuff2/actions/runs/12345",
        &run_path,
    ));

    let runs_sample = r#"{"total_count":2,"workflow_runs":[{"id":99,"name":"Build Rust/WASM and deploy Cloudflare Worker","status":"completed","conclusion":"success","html_url":"https://github.com/o/r/actions/runs/99","created_at":"2026-12-29T00:00:00Z","updated_at":"2026-12-29T00:01:00Z","event":"workflow_dispatch","head_branch":"main"},{"id":98,"status":"in_progress","conclusion":null}]}"#;
    let runs = parse_gh_runs(runs_sample);
    let runs_ok = runs
        .as_ref()
        .map(|r| {
            r.len() == 2
                && r[0].id == 99
                && r[0].status == "completed"
                && r[0].conclusion.as_deref() == Some("success")
                && r[1].conclusion.is_none()
        })
        .unwrap_or(false);
    out.push(check(
        "gh_parse_runs",
        "GitHub workflow_runs list parses id, status, conclusion and url",
        runs_ok,
        &format!("runs={:?}", runs.map(|r| r.len()).unwrap_or(0)),
    ));

    let single = parse_gh_run(r#"{"id":99,"status":"completed","conclusion":"failure","html_url":"https://github.com/o/r/actions/runs/99","head_branch":"main"}"#);
    out.push(check(
        "gh_parse_run",
        "GitHub single run parses failure conclusion",
        single.as_ref().map(|r| r.conclusion.as_deref() == Some("failure")).unwrap_or(false),
        &format!("run={:?}", single.map(|r| r.conclusion).unwrap_or(None)),
    ));

    let mutated = parse_gh_run(r#"{"message":"Bad credentials"}"#);
    let mutated_err = mutated.err();
    out.push(check(
        "gh_parse_error",
        "GitHub API error message becomes an error",
        mutated_err.as_ref().map(|e| e.contains("Bad credentials")).unwrap_or(false),
        &mutated_err.unwrap_or_else(|| "no error".into()),
    ));

    let picked = parse_gh_runs(runs_sample)
        .ok()
        .and_then(|r| first_new_run(&[98, 97], &r));
    out.push(check(
        "gh_pick_new_run",
        "post-dispatch run selection picks the run id absent before dispatch",
        picked.as_ref().map(|r| r.id == 99).unwrap_or(false),
        &format!("picked={:?}", picked.map(|r| r.id)),
    ));

    let slug_cases = [
        ("jmikedupont2/freebuff2", Some(("jmikedupont2", "freebuff2"))),
        ("https://github.com/jmikedupont2/freebuff2.git", Some(("jmikedupont2", "freebuff2"))),
        ("git@github.com:jmikedupont2/freebuff2.git", Some(("jmikedupont2", "freebuff2"))),
        ("not-a-repo", None),
        ("a/b/c", None),
    ];
    let slug_ok = slug_cases.iter().all(|(input, want)| {
        let got = parse_repo_spec(input);
        match want {
            Some((o, r)) => got.as_ref().map(|(go, gr)| go == o && gr == r).unwrap_or(false),
            None => got.is_none(),
        }
    });
    out.push(check(
        "parse_repo_spec",
        "owner/repo and GitHub remote URLs parse to owner and repo",
        slug_ok,
        "owner/repo, https and ssh forms",
    ));

    out
}

pub fn selftest_passed() -> bool {
    selftest().iter().all(|c| c.passed)
}

/// Emit one Rust integration test per selftest check. The generated file is
/// compiled by `cargo test`; it is the current stand-in for tests emitted by
/// the compiler pipeline.
pub fn emit_tests() -> String {
    let mut lines = String::new();
    lines.push_str("// Generated by `cf-client emit-tests`. DO NOT EDIT.\n");
    lines.push_str("use cf_client::selftest;\n\n");
    lines.push_str("#[test]\nfn all_selftest_checks_pass() {\n    let checks = selftest();\n    let failed: Vec<_> = checks.iter().filter(|c| !c.passed).map(|c| c.id.clone()).collect();\n    assert!(failed.is_empty(), \"failed checks: {:?}\", failed);\n}\n\n");
    for c in selftest() {
        lines.push_str(&format!(
            "#[test]\nfn check_{}() {{\n    let checks = selftest();\n    let item = checks.iter().find(|c| c.id == \"{}\").expect(\"missing check {}\");\n    assert!(item.passed, \"{}\");\n}}\n\n",
            c.id,
            c.id,
            c.id,
            c.evidence.replace('"', "'").replace('{', "{{").replace('}', "}}")
        ));
    }
    lines
}

// ---------------------------------------------------------------- wasm ABI

fn cstr_arg(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }.to_string_lossy().to_string()
}

fn to_c_string(s: String) -> *mut c_char {
    CString::new(s.replace('\0', "")).unwrap_or_default().into_raw()
}

#[no_mangle]
pub extern "C" fn cf_client_version() -> *mut c_char {
    to_c_string(VERSION.to_string())
}

#[no_mangle]
pub extern "C" fn cf_client_list_workers_url(account_ptr: *const c_char, base_ptr: *const c_char) -> *mut c_char {
    let account = cstr_arg(account_ptr);
    let base = cstr_arg(base_ptr);
    let base = if base.trim().is_empty() { api_base() } else { base };
    to_c_string(request_url(&base, &list_workers_path(&account)))
}

#[no_mangle]
pub extern "C" fn cf_client_parse_workers(json_ptr: *const c_char) -> *mut c_char {
    let text = cstr_arg(json_ptr);
    let out = match parse_workers_list(&text) {
        Ok(workers) => serde_json::to_string(&workers).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}")),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    };
    to_c_string(out)
}

#[no_mangle]
pub extern "C" fn cf_client_asset_manifest(json_ptr: *const c_char) -> *mut c_char {
    // Input: JSON array of {"path": "...", "content": "..."} text entries.
    let text = cstr_arg(json_ptr);
    let out = match serde_json::from_str::<Vec<serde_json::Value>>(&text) {
        Ok(items) => {
            let files: Vec<(String, Vec<u8>)> = items
                .into_iter()
                .map(|v| {
                    let path = v.get("path").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let content = v.get("content").and_then(|x| x.as_str()).unwrap_or("").as_bytes().to_vec();
                    (path, content)
                })
                .collect();
            serde_json::to_string(&build_manifest(&files)).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
        }
        Err(e) => serde_json::json!({ "error": format!("invalid input: {e}") }).to_string(),
    };
    to_c_string(out)
}

#[no_mangle]
pub extern "C" fn cf_client_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

// ---------------------------------------------------------------- deploy helpers

/// Standard base64 without padding line breaks.
pub fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn push_part(
    body: &mut Vec<u8>,
    boundary: &str,
    name: &str,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
) {
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n");
}

/// Build the `POST .../workers/assets/upload?base64=true` multipart body.
/// Each part is named by asset hash and carries the base64 text plus MIME type.
pub fn assets_upload_form(
    boundary: &str,
    entries: &[(&str, &str, &[u8])],
) -> MultipartUpload {
    let mut body: Vec<u8> = Vec::new();
    for (hash, mime, bytes) in entries {
        let encoded = b64_encode(bytes);
        push_part(&mut body, boundary, hash, hash, mime, encoded.as_bytes());
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    MultipartUpload {
        content_type: format!("multipart/form-data; boundary={boundary}"),
        body,
    }
}

/// MIME type for an asset file, matching wrangler-legacy's mime_guess fallback.
pub fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html",
        "js" | "mjs" | "cjs" => "application/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "txt" | "md" => "text/plain",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "map" => "application/json",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

/// Module content type for a Worker module file.
pub fn module_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "js" | "mjs" | "cjs" => "application/javascript+module",
        "wasm" => "application/wasm",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployModule {
    pub name: String,
    pub content_type: String,
    pub path: PathBuf,
}

fn collect_module_paths(
    root: &Path,
    dir: &Path,
    exclude: Option<&Path>,
    out: &mut Vec<DeployModule>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let path = entry.path();
        let meta = std::fs::metadata(&path).map_err(|e| format!("stat {}: {e}", path.display()))?;
        if meta.is_dir() {
            if let Some(ex) = exclude {
                if path == ex {
                    continue;
                }
            }
            collect_module_paths(root, &path, exclude, out)?;
        } else if meta.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "js" | "mjs" | "cjs" | "wasm") {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("relative path: {e}"))?;
            let name = format!("./{}", rel.to_string_lossy().replace('\\', "/"));
            out.push(DeployModule {
                name,
                content_type: module_content_type(&path).to_string(),
                path: path.clone(),
            });
        }
    }
    Ok(())
}

/// Collect Worker modules from the main module's directory. The main module
/// is first; optional asset directory is skipped.
pub fn collect_modules(
    main_path: &Path,
    asset_dir: Option<&Path>,
) -> Result<(String, Vec<DeployModule>), String> {
    let main_path = main_path
        .canonicalize()
        .map_err(|e| format!("main {}: {e}", main_path.display()))?;
    if !main_path.is_file() {
        return Err(format!("main module {} is not a file", main_path.display()));
    }
    let root = main_path
        .parent()
        .ok_or_else(|| "main module has no parent directory".to_string())?
        .to_path_buf();
    let exclude = asset_dir.and_then(|d| d.canonicalize().ok());
    let mut all = Vec::new();
    collect_module_paths(&root, &root, exclude.as_deref(), &mut all)?;
    let main_rel = main_path
        .strip_prefix(&root)
        .map_err(|e| format!("main relative path: {e}"))?;
    let main_name = format!("./{}", main_rel.to_string_lossy().replace('\\', "/"));
    let mut ordered = Vec::new();
    if let Some(pos) = all.iter().position(|m| m.name == main_name) {
        let m = all.remove(pos);
        ordered.push(m);
    } else {
        ordered.push(DeployModule {
            name: main_name.clone(),
            content_type: module_content_type(&main_path).to_string(),
            path: main_path.clone(),
        });
    }
    // Skip the duplicate main if it was already present.
    for m in all {
        if m.name != main_name {
            ordered.push(m);
        }
    }
    Ok((main_name, ordered))
}

/// Pure helper used by selftest: put the main module first.
pub fn collect_modules_str(
    main_module: &str,
    entries: &[(String, String)],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(e) = entries.iter().find(|(n, _)| n == main_module) {
        out.push(e.clone());
    }
    for e in entries {
        if e.0 != main_module {
            out.push(e.clone());
        }
    }
    out
}

/// Build Worker script upload metadata JSON.
pub fn script_metadata_json(
    main_module: &str,
    compatibility_date: &str,
    bindings: &[serde_json::Value],
    migrations: Option<&serde_json::Value>,
    vars: &[(String, String)],
    assets_jwt: Option<&str>,
) -> String {
    let mut all_bindings = bindings.to_vec();
    for (name, text) in vars {
        all_bindings.push(serde_json::json!({
            "type": "plain_text",
            "name": name,
            "text": text,
        }));
    }
    let mut meta = serde_json::Map::new();
    meta.insert("main_module".into(), serde_json::json!(main_module));
    meta.insert("bindings".into(), serde_json::json!(all_bindings));
    meta.insert("compatibility_date".into(), serde_json::json!(compatibility_date));
    if let Some(m) = migrations {
        meta.insert("migrations".into(), m.clone());
    }
    if let Some(jwt) = assets_jwt {
        meta.insert("assets".into(), serde_json::json!({ "jwt": jwt }));
    }
    serde_json::Value::Object(meta).to_string()
}

/// Build the `PUT .../workers/scripts/{name}` multipart body with a metadata
/// part and one part per module.
pub fn build_script_form(
    metadata: &str,
    modules: &[(String, String, Vec<u8>)],
    boundary: &str,
) -> MultipartUpload {
    let mut body: Vec<u8> = Vec::new();
    push_part(&mut body, boundary, "metadata", "metadata.json", "application/json", metadata.as_bytes());
    for (name, content_type, bytes) in modules {
        push_part(&mut body, boundary, name, name, content_type, bytes);
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    MultipartUpload {
        content_type: format!("multipart/form-data; boundary={boundary}"),
        body,
    }
}
