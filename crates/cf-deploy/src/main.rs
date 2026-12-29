//! cf-deploy CLI: offline selftest, asset manifest, and Cloudflare Worker
//! deploy (module workers with static assets) through the Cloudflare v4 REST
//! API. The library half (`cf_deploy`) is pure Rust and also compiles to
//! wasm32; this binary runs natively in CI and sends credentials to curl on
//! stdin, never on argv or in logs.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const REGISTRY: &str = "/mnt/data1/kant/pastebin/.sops/registry.sops.yaml";

fn usage() -> String {
    "usage:\n  cf-deploy selftest [--json]\n  cf-deploy manifest DIR [--json]\n  cf-deploy list-workers [--json]\n  cf-deploy deploy --config PATH [--dry-run] [--json]\n  cf-deploy gh-dispatch --repo OWNER/REPO --workflow FILE --ref REF [--json]\n  cf-deploy deploy-github --config PATH [--repo OWNER/REPO] [--workflow cloudflare.yml] [--ref main] [--worker NAME] [--timeout SECS] [--interval SECS] [--no-verify] [--json]\n".to_string()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprint!("{}", usage());
        std::process::exit(2);
    }
    let code = match args[0].as_str() {
        "selftest" => cmd_selftest(&args[1..]),
        "manifest" => cmd_manifest(&args[1..]),
        "list-workers" => cmd_list_workers(&args[1..]),
        "deploy" => cmd_deploy(&args[1..]),
        "gh-dispatch" => cmd_gh_dispatch(&args[1..]),
        "deploy-github" => cmd_deploy_github(&args[1..]),
        "-h" | "--help" | "help" => {
            print!("{}", usage());
            0
        }
        other => {
            eprintln!("cf-deploy: unknown command '{}'", other);
            eprint!("{}", usage());
            2
        }
    };
    std::process::exit(code);
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn cmd_selftest(args: &[String]) -> i32 {
    let checks = cf_deploy::selftest();
    if has(args, "--json") {
        println!("{}", serde_json::to_string_pretty(&checks).unwrap_or_else(|_| "[]".into()));
    } else {
        for c in &checks {
            println!("{}  {}  {}", if c.passed { "PASS" } else { "FAIL" }, c.id, c.evidence);
        }
        let passed = checks.iter().filter(|c| c.passed).count();
        println!("{} / {} checks passed", passed, checks.len());
    }
    if checks.iter().all(|c| c.passed) { 0 } else { 1 }
}

fn cmd_manifest(args: &[String]) -> i32 {
    let Some(dir) = args.first().filter(|a| !a.starts_with("--")) else {
        eprintln!("cf-deploy manifest: missing DIR");
        return 2;
    };
    match cf_deploy::build_manifest_dir(Path::new(dir)) {
        Ok(manifest) => {
            if has(args, "--json") {
                println!("{}", serde_json::to_string_pretty(&manifest).unwrap_or_default());
            } else {
                for (path, entry) in &manifest {
                    println!("{}  {}  {}", entry.hash, entry.size, path);
                }
                println!("{} files", manifest.len());
            }
            0
        }
        Err(e) => {
            eprintln!("cf-deploy manifest: {e}");
            1
        }
    }
}

struct Credentials {
    account_id: String,
    api_token: String,
}

fn resolve_credentials() -> Result<Credentials, String> {
    let env_account = std::env::var("CLOUDFLARE_ACCOUNT_ID").ok().filter(|s| !s.is_empty());
    let env_token = std::env::var("CLOUDFLARE_API_TOKEN")
        .ok()
        .or_else(|| std::env::var("CF_API_TOKEN").ok())
        .filter(|s| !s.is_empty());
    if let (Some(account_id), Some(api_token)) = (env_account.clone(), env_token.clone()) {
        return Ok(Credentials { account_id, api_token });
    }
    let key = std::env::var("SOPS_AGE_KEY_FILE").ok().filter(|p| !p.trim().is_empty()).or_else(|| {
        let home = std::env::var("HOME").unwrap_or_default();
        let cand = format!("{}/.config/sops/age/keys.txt", home);
        if Path::new(&cand).is_file() { Some(cand) } else { None }
    });
    let mut cmd = Command::new("sops");
    cmd.args(["-d", "--output-type", "json", REGISTRY]);
    if let Some(k) = &key {
        cmd.env("SOPS_AGE_KEY_FILE", k);
    }
    let out = cmd.output().map_err(|e| format!("sops spawn failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("sops -d failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("sops JSON: {e}"))?;
    let cf = doc.get("cloudflare").ok_or("registry has no cloudflare block")?;
    let account_id = cf
        .get("account_id")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or(env_account)
        .ok_or("no cloudflare.account_id")?;
    let api_token = cf
        .get("api_token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or(env_token)
        .ok_or("no cloudflare.api_token")?;
    Ok(Credentials { account_id, api_token })
}

fn curl_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn curl_body_url(url: &str, path: &str) -> String {
    format!("{}/{}", url.trim_end_matches('/'), path.trim_start_matches('/'))
}

static BODY_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Send a request with curl. The URL, method and all headers go in a stdin
/// config; a request body, when present, goes through a temp file passed in
/// argv. Tokens never reach argv, stdout or stderr.
fn curl_send_headers(
    method: &str,
    base: &str,
    path: &str,
    headers: &[String],
    content_type: Option<&str>,
    body: Option<&[u8]>,
) -> Result<serde_json::Value, String> {
    let url = curl_body_url(base, path);
    let mut config = format!(
        "url = \"{}\"\nrequest = \"{}\"\n",
        curl_escape(&url),
        curl_escape(method),
    );
    for h in headers {
        config.push_str(&format!("header = \"{}\"\n", curl_escape(h)));
    }
    if let Some(ct) = content_type {
        config.push_str(&format!("header = \"Content-Type: {}\"\n", curl_escape(ct)));
    }
    let mut temp_path: Option<PathBuf> = None;
    if let Some(bytes) = body {
        let n = BODY_COUNTER.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("cf-deploy-{}-{}.body", std::process::id(), n));
        std::fs::write(&p, bytes).map_err(|e| format!("write temp body: {e}"))?;
        temp_path = Some(p);
    }
    let mut cmd = Command::new("curl");
    cmd.args(["--silent", "--show-error", "--fail-with-body", "--max-time", "180", "--config", "-"]);
    if let Some(p) = &temp_path {
        cmd.arg("--data-binary").arg(format!("@{}", p.display()));
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let result = (|| {
        let mut child = cmd.spawn().map_err(|e| format!("curl spawn failed: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(config.as_bytes()).map_err(|e| format!("curl stdin: {e}"))?;
        }
        let out = child.wait_with_output().map_err(|e| format!("curl wait: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let snippet: String = text.chars().take(400).collect();
            return Err(format!(
                "curl failed ({}): {} {}",
                out.status.code().unwrap_or(-1),
                stderr.trim(),
                snippet
            ));
        }
        if text.trim().is_empty() {
            return Ok(serde_json::json!({}));
        }
        serde_json::from_str(&text).map_err(|e| format!("invalid JSON from API: {e}"))
    })();
    if let Some(p) = temp_path {
        let _ = std::fs::remove_file(p);
    }
    result
}

fn curl_send(
    method: &str,
    base: &str,
    path: &str,
    token: &str,
    content_type: Option<&str>,
    body: Option<&[u8]>,
) -> Result<serde_json::Value, String> {
    let headers = vec![cf_deploy::auth_header(token)];
    curl_send_headers(method, base, path, &headers, content_type, body)
}

fn list_workers(base: &str, creds: &Credentials) -> Result<Vec<cf_deploy::WorkerSummary>, String> {
    let path = cf_deploy::list_workers_path(&creds.account_id);
    let value = curl_send("GET", base, &path, &creds.api_token, None, None)?;
    cf_deploy::parse_workers_list(&value.to_string())
}

fn cmd_list_workers(args: &[String]) -> i32 {
    let creds = match resolve_credentials() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cf-deploy list-workers: {e}");
            return 1;
        }
    };
    match list_workers(&cf_deploy::api_base(), &creds) {
        Ok(workers) => {
            if has(args, "--json") {
                println!("{}", serde_json::to_string_pretty(&workers).unwrap_or_default());
            } else {
                for w in &workers {
                    println!("{}  {:12}  {}", w.modified_on, &w.etag, w.name);
                }
                println!("{} workers", workers.len());
            }
            0
        }
        Err(e) => {
            eprintln!("cf-deploy list-workers: {e}");
            1
        }
    }
}

#[derive(Debug, Default)]
struct DeployConfig {
    name: String,
    main: String,
    compatibility_date: String,
    assets_dir: Option<PathBuf>,
    assets_binding: Option<String>,
    bindings: Vec<serde_json::Value>,
    vars: Vec<(String, String)>,
    migration_steps: Vec<(String, serde_json::Value)>,
}

fn string_field(table: &toml::Value, key: &str) -> Option<String> {
    table.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn load_deploy_config(config_path: &Path) -> Result<DeployConfig, String> {
    let text = std::fs::read_to_string(config_path)
        .map_err(|e| format!("read {}: {e}", config_path.display()))?;
    let doc: toml::Value = toml::from_str(&text).map_err(|e| format!("parse TOML: {e}"))?;
    let base = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let name = string_field(&doc, "name").ok_or("wrangler config: missing top-level name")?;
    let main = match string_field(&doc, "main") {
        Some(m) => m,
        None => {
            let b = doc.get("build").and_then(|b| b.get("upload")).ok_or("wrangler config: missing top-level main")?;
            string_field(b, "main").ok_or("wrangler config: missing build.upload.main")?
        }
    };
    let compatibility_date = string_field(&doc, "compatibility_date").unwrap_or_else(|| "2026-01-01".to_string());

    let mut cfg = DeployConfig {
        name,
        main,
        compatibility_date,
        ..Default::default()
    };

    if let Some(assets) = doc.get("assets").and_then(|a| a.as_table()) {
        if let Some(dir) = assets.get("directory").and_then(|d| d.as_str()) {
            let p = base.join(dir);
            if p.is_dir() {
                cfg.assets_dir = Some(p);
            } else {
                return Err(format!("assets directory {} does not exist", p.display()));
            }
        }
        cfg.assets_binding = Some(
            assets
                .get("binding")
                .and_then(|b| b.as_str())
                .unwrap_or("ASSETS")
                .to_string(),
        );
    }

    if let Some(bindings) = doc.get("durable_objects").and_then(|d| d.get("bindings")).and_then(|b| b.as_array()) {
        for b in bindings {
            let bname = string_field(b, "name").ok_or("durable_objects binding without name")?;
            let class_name = string_field(b, "class_name").ok_or("durable_objects binding without class_name")?;
            let mut obj = serde_json::json!({
                "type": "durable_object_namespace",
                "name": bname,
                "class_name": class_name,
            });
            if let Some(script_name) = string_field(b, "script_name") {
                obj["script_name"] = serde_json::json!(script_name);
            }
            cfg.bindings.push(obj);
        }
    }
    if let Some(assets_binding) = &cfg.assets_binding {
        if cfg.assets_dir.is_some() {
            cfg.bindings.push(serde_json::json!({
                "type": "assets",
                "name": assets_binding,
            }));
        }
    }

    if let Some(vars) = doc.get("vars").and_then(|v| v.as_table()) {
        for (k, v) in vars {
            let text = match v {
                toml::Value::String(s) => s.clone(),
                toml::Value::Integer(i) => i.to_string(),
                toml::Value::Float(f) => f.to_string(),
                toml::Value::Boolean(b) => b.to_string(),
                _ => continue,
            };
            cfg.vars.push((k.clone(), text));
        }
    }

    if let Some(migrations) = doc.get("migrations").and_then(|m| m.as_array()) {
        for m in migrations {
            let tag = string_field(m, "tag").ok_or("migration entry without tag")?;
            let mut step = serde_json::Map::new();
            for key in [
                "new_classes",
                "new_sqlite_classes",
                "deleted_classes",
                "renamed_classes",
                "transferred_classes",
            ] {
                if let Some(arr) = m.get(key).and_then(|a| a.as_array()) {
                    if !arr.is_empty() {
                        let json_arr = serde_json::to_value(arr)
                            .map_err(|e| format!("migration {key}: {e}"))?;
                        step.insert(key.to_string(), json_arr);
                    }
                }
            }
            cfg.migration_steps.push((tag, serde_json::Value::Object(step)));
        }
    }

    Ok(cfg)
}

fn compute_migrations(
    steps: &[(String, serde_json::Value)],
    current_tag: Option<&str>,
    dry_run: bool,
) -> Option<serde_json::Value> {
    if steps.is_empty() {
        return None;
    }
    let new_tag = steps.last().map(|(t, _)| t.clone())?;
    if !dry_run && current_tag == Some(new_tag.as_str()) {
        return None;
    }
    let start = match current_tag {
        Some(tag) => steps.iter().position(|(t, _)| t == tag).map(|p| p + 1).unwrap_or(0),
        None => 0,
    };
    if !dry_run && start >= steps.len() {
        return None;
    }
    let remaining: Vec<serde_json::Value> = steps[start..].iter().map(|(_, v)| v.clone()).collect();
    if remaining.is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "old_tag": current_tag,
        "new_tag": new_tag,
        "steps": remaining,
    }))
}

fn boundary() -> String {
    let n = BODY_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("----cf-deploy-{}-{}", std::process::id(), n)
}

fn cmd_deploy(args: &[String]) -> i32 {
    let Some(config_path) = flag(args, "--config") else {
        eprintln!("cf-deploy deploy: missing --config PATH");
        return 2;
    };
    let dry_run = has(args, "--dry-run");
    let json_out = has(args, "--json");
    match deploy(Path::new(&config_path), dry_run) {
        Ok(summary) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
            } else {
                println!("{}", summary.get("message").and_then(|m| m.as_str()).unwrap_or("ok"));
            }
            0
        }
        Err(e) => {
            eprintln!("cf-deploy deploy: {e}");
            1
        }
    }
}

fn deploy(config_path: &Path, dry_run: bool) -> Result<serde_json::Value, String> {
    let cfg = load_deploy_config(config_path)?;
    let base = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let main_path = base.join(&cfg.main);
    let (main_module, modules) = cf_deploy::collect_modules(&main_path, cfg.assets_dir.as_deref())?;
    let mut module_parts: Vec<(String, String, Vec<u8>)> = Vec::new();
    for m in &modules {
        let bytes = std::fs::read(&m.path).map_err(|e| format!("read {}: {e}", m.path.display()))?;
        module_parts.push((m.name.clone(), m.content_type.clone(), bytes));
    }

    let mut manifest: BTreeMap<String, cf_deploy::AssetEntry> = BTreeMap::new();
    let mut asset_paths: BTreeMap<String, PathBuf> = BTreeMap::new();
    if let Some(dir) = &cfg.assets_dir {
        manifest = cf_deploy::build_manifest_dir(dir)?;
        for key in manifest.keys() {
            let rel = key.trim_start_matches('/');
            asset_paths.insert(key.clone(), dir.join(rel));
        }
    }

    let current_tag: Option<String> = if dry_run {
        None
    } else {
        let creds = resolve_credentials()?;
        let base_url = cf_deploy::api_base();
        let workers = list_workers(&base_url, &creds)?;
        workers
            .into_iter()
            .find(|w| w.name == cfg.name)
            .and_then(|w| w.migration_tag)
    };

    let migrations = compute_migrations(&cfg.migration_steps, current_tag.as_deref(), dry_run);

    if dry_run {
        let metadata = cf_deploy::script_metadata_json(
            &main_module,
            &cfg.compatibility_date,
            &cfg.bindings,
            migrations.as_ref(),
            &cfg.vars,
            cfg.assets_dir.as_ref().map(|_| "<assets-completion-jwt>"),
        );
        let module_names: Vec<String> = module_parts.iter().map(|(n, t, b)| format!("{} ({}, {} bytes)", n, t, b.len())).collect();
        return Ok(serde_json::json!({
            "ok": true,
            "dry_run": true,
            "name": cfg.name,
            "main_module": main_module,
            "modules": module_names,
            "assets": manifest.len(),
            "assets_binding": cfg.assets_binding,
            "metadata": serde_json::from_str::<serde_json::Value>(&metadata).unwrap_or(serde_json::Value::String(metadata)),
            "message": format!("dry-run: worker {} with {} module(s) and {} asset(s)", cfg.name, module_parts.len(), manifest.len()),
        }));
    }

    let creds = resolve_credentials()?;
    let base_url = cf_deploy::api_base();

    // 1. Upload static assets (Cloudflare Assets Upload Session).
    let mut assets_jwt: Option<String> = None;
    if !manifest.is_empty() {
        let session_path = cf_deploy::assets_upload_session_path(&creds.account_id, &cfg.name);
        let session_body = serde_json::json!({ "manifest": manifest }).to_string();
        let session = curl_send(
            "POST",
            &base_url,
            &session_path,
            &creds.api_token,
            Some("application/json"),
            Some(session_body.as_bytes()),
        )?;
        let result = session.get("result").ok_or("assets upload session response missing result")?;
        let session_jwt = result
            .get("jwt")
            .and_then(|v| v.as_str())
            .ok_or("assets upload session response missing jwt")?
            .to_string();
        let buckets: Vec<Vec<String>> = result
            .get("buckets")
            .and_then(|v| v.as_array())
            .map(|buckets| {
                buckets
                    .iter()
                    .map(|bucket| {
                        bucket
                            .as_array()
                            .map(|items| items.iter().filter_map(|i| i.as_str().map(str::to_string)).collect())
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut completion_jwt: Option<String> = None;
        if !buckets.is_empty() {
            let upload_path = cf_deploy::assets_upload_path(&creds.account_id);
            for bucket in &buckets {
                let mut entries: Vec<(String, String, Vec<u8>)> = Vec::new();
                for hash in bucket {
                    let path = asset_paths
                        .iter()
                        .find_map(|(key, p)| manifest.get(key).filter(|e| &e.hash == hash).map(|_| p.clone()))
                        .ok_or_else(|| format!("upload session asked for unknown asset hash {hash}"))?;
                    let bytes = std::fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
                    let mime = cf_deploy::mime_for_path(&path).to_string();
                    entries.push((hash.clone(), mime, bytes));
                }
                let refs: Vec<(&str, &str, &[u8])> = entries
                    .iter()
                    .map(|(h, m, b)| (h.as_str(), m.as_str(), b.as_slice()))
                    .collect();
                let form = cf_deploy::assets_upload_form(&boundary(), &refs);
                let resp = curl_send(
                    "POST",
                    &base_url,
                    &upload_path,
                    &session_jwt,
                    Some(&form.content_type),
                    Some(&form.body),
                )?;
                if let Some(jwt) = resp
                    .pointer("/result/jwt")
                    .and_then(|v| v.as_str())
                    .filter(|j| !j.is_empty())
                {
                    completion_jwt = Some(jwt.to_string());
                }
            }
        }
        assets_jwt = Some(completion_jwt.unwrap_or(session_jwt));
    }

    // 2. Upload the Worker script (metadata + modules).
    let metadata = cf_deploy::script_metadata_json(
        &main_module,
        &cfg.compatibility_date,
        &cfg.bindings,
        migrations.as_ref(),
        &cfg.vars,
        assets_jwt.as_deref(),
    );
    let form = cf_deploy::build_script_form(&metadata, &module_parts, &boundary());
    let upload_path = cf_deploy::script_upload_path(&creds.account_id, &cfg.name);
    let resp = curl_send(
        "PUT",
        &base_url,
        &upload_path,
        &creds.api_token,
        Some(&form.content_type),
        Some(&form.body),
    )?;
    let ok = resp.get("success").and_then(|v| v.as_bool()).unwrap_or(true);
    if !ok {
        return Err(format!("script upload failed: {}", resp));
    }
    let script_id = resp
        .pointer("/result/id")
        .and_then(|v| v.as_str())
        .unwrap_or(&cfg.name)
        .to_string();
    Ok(serde_json::json!({
        "ok": true,
        "dry_run": false,
        "name": cfg.name,
        "script_id": script_id,
        "modules": module_parts.len(),
        "assets": manifest.len(),
        "message": format!("deployed {}: {} module(s), {} asset(s)", cfg.name, module_parts.len(), manifest.len()),
    }))
}

// ---------------------------------------------------------------- GitHub Actions API

fn resolve_github_token() -> Result<String, String> {
    for key in ["GITHUB_TOKEN", "GH_TOKEN"] {
        if let Ok(v) = std::env::var(key) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Ok(v);
            }
        }
    }
    let out = Command::new("gh")
        .args(["auth", "token"])
        .output()
        .map_err(|e| format!("no GITHUB_TOKEN/GH_TOKEN and gh auth token failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "no GitHub token: set GITHUB_TOKEN or run gh auth login ({})",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if token.is_empty() {
        return Err("gh auth token returned an empty token".to_string());
    }
    Ok(token)
}

fn resolve_github_repo(opt: Option<String>) -> Result<(String, String), String> {
    if let Some(spec) = opt {
        return cf_deploy::parse_repo_spec(&spec)
            .ok_or_else(|| format!("invalid --repo {spec:?}; use owner/repo"));
    }
    let out = Command::new("git")
        .args(["remote", "get-url", "origin"])
        .output()
        .map_err(|e| format!("no --repo and git remote failed: {e}"))?;
    if !out.status.success() {
        return Err("no --repo and no git origin remote".to_string());
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    cf_deploy::parse_repo_spec(&url).ok_or_else(|| format!("cannot parse git origin {url:?}"))
}

fn validate_workflow(workflow: &str) -> Result<(), String> {
    if workflow.is_empty()
        || workflow.contains('/')
        || workflow.contains("..")
        || !workflow
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("invalid workflow file name {workflow:?}"));
    }
    Ok(())
}

fn gh_send(
    method: &str,
    path: &str,
    token: &str,
    body: Option<&[u8]>,
) -> Result<serde_json::Value, String> {
    let headers = vec![
        cf_deploy::auth_header(token),
        "Accept: application/vnd.github+json".to_string(),
        "X-GitHub-Api-Version: 2022-11-28".to_string(),
        "User-Agent: cf-deploy".to_string(),
    ];
    curl_send_headers(
        method,
        &cf_deploy::github_api_base(),
        path,
        &headers,
        body.map(|_| "application/json"),
        body,
    )
}

fn gh_dispatch(
    repo: &(String, String),
    workflow: &str,
    gitref: &str,
    token: &str,
) -> Result<(), String> {
    let path = cf_deploy::gh_dispatch_path(&repo.0, &repo.1, workflow);
    let body = serde_json::json!({ "ref": gitref }).to_string();
    gh_send("POST", &path, token, Some(body.as_bytes()))?;
    Ok(())
}

fn gh_list_runs(
    repo: &(String, String),
    workflow: &str,
    gitref: &str,
    token: &str,
) -> Result<Vec<cf_deploy::GhRun>, String> {
    let path = cf_deploy::gh_runs_path(&repo.0, &repo.1, workflow, gitref);
    let value = gh_send("GET", &path, token, None)?;
    cf_deploy::parse_gh_runs(&value.to_string())
}

fn gh_get_run(
    repo: &(String, String),
    run_id: u64,
    token: &str,
) -> Result<cf_deploy::GhRun, String> {
    let path = cf_deploy::gh_run_path(&repo.0, &repo.1, run_id);
    let value = gh_send("GET", &path, token, None)?;
    cf_deploy::parse_gh_run(&value.to_string())
}

fn verify_cf_worker(name: &str) -> Result<serde_json::Value, String> {
    let creds = resolve_credentials()?;
    let workers = list_workers(&cf_deploy::api_base(), &creds)?;
    let worker = workers
        .into_iter()
        .find(|w| w.name == name)
        .ok_or_else(|| format!("Cloudflare worker {name:?} not found after deploy"))?;
    Ok(serde_json::json!({
        "name": worker.name,
        "etag": worker.etag,
        "modified_on": worker.modified_on,
        "migration_tag": worker.migration_tag,
    }))
}

fn cmd_gh_dispatch(args: &[String]) -> i32 {
    let Some(repo_spec) = flag(args, "--repo") else {
        eprintln!("cf-deploy gh-dispatch: missing --repo OWNER/REPO");
        return 2;
    };
    let Some(workflow) = flag(args, "--workflow") else {
        eprintln!("cf-deploy gh-dispatch: missing --workflow FILE");
        return 2;
    };
    let Some(gitref) = flag(args, "--ref") else {
        eprintln!("cf-deploy gh-dispatch: missing --ref REF");
        return 2;
    };
    if let Err(e) = validate_workflow(&workflow) {
        eprintln!("cf-deploy gh-dispatch: {e}");
        return 2;
    }
    let repo = match resolve_github_repo(Some(repo_spec)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cf-deploy gh-dispatch: {e}");
            return 1;
        }
    };
    let token = match resolve_github_token() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cf-deploy gh-dispatch: {e}");
            return 1;
        }
    };
    match gh_dispatch(&repo, &workflow, &gitref, &token) {
        Ok(()) => {
            let summary = serde_json::json!({
                "ok": true,
                "repo": format!("{}/{}", repo.0, repo.1),
                "workflow": workflow,
                "ref": gitref,
                "message": format!("dispatched {}/{} {} on {}", repo.0, repo.1, workflow, gitref),
            });
            if has(args, "--json") {
                println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
            } else {
                println!("{}", summary["message"].as_str().unwrap_or("ok"));
            }
            0
        }
        Err(e) => {
            eprintln!("cf-deploy gh-dispatch: {e}");
            1
        }
    }
}

fn sleep_secs(secs: u64) {
    std::thread::sleep(std::time::Duration::from_secs(secs));
}

fn cmd_deploy_github(args: &[String]) -> i32 {
    let Some(config_path) = flag(args, "--config") else {
        eprintln!("cf-deploy deploy-github: missing --config PATH");
        return 2;
    };
    let workflow = flag(args, "--workflow").unwrap_or_else(|| "cloudflare.yml".to_string());
    let gitref = flag(args, "--ref").unwrap_or_else(|| "main".to_string());
    let timeout: u64 = flag(args, "--timeout")
        .and_then(|v| v.parse().ok())
        .unwrap_or(900);
    let interval: u64 = flag(args, "--interval")
        .and_then(|v| v.parse().ok())
        .unwrap_or(5)
        .max(1);
    let json_out = has(args, "--json");
    let no_verify = has(args, "--no-verify");
    if let Err(e) = validate_workflow(&workflow) {
        eprintln!("cf-deploy deploy-github: {e}");
        return 2;
    }
    let cfg = match load_deploy_config(Path::new(&config_path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cf-deploy deploy-github: {e}");
            return 1;
        }
    };
    let worker_name = flag(args, "--worker")
        .or_else(|| {
            std::env::var("CLOUDFLARE_WORKER_NAME")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| cfg.name.clone());
    let repo = match resolve_github_repo(flag(args, "--repo")) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cf-deploy deploy-github: {e}");
            return 1;
        }
    };
    let token = match resolve_github_token() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cf-deploy deploy-github: {e}");
            return 1;
        }
    };

    let started = std::time::Instant::now();
    let before_worker: Option<serde_json::Value> = if no_verify {
        None
    } else {
        verify_cf_worker(&worker_name).ok()
    };
    let before: Vec<u64> = match gh_list_runs(&repo, &workflow, &gitref, &token) {
        Ok(runs) => runs.into_iter().map(|r| r.id).collect(),
        Err(_) => Vec::new(),
    };
    if let Err(e) = gh_dispatch(&repo, &workflow, &gitref, &token) {
        eprintln!("cf-deploy deploy-github: dispatch failed: {e}");
        return 1;
    }
    if !json_out {
        println!(
            "dispatched {}/{} {} on {}",
            repo.0, repo.1, workflow, gitref
        );
    }

    // Wait for the new run to appear.
    let run = loop {
        if started.elapsed().as_secs() >= timeout {
            eprintln!("cf-deploy deploy-github: timed out waiting for a new workflow run");
            return 1;
        }
        sleep_secs(interval.min(3));
        match gh_list_runs(&repo, &workflow, &gitref, &token) {
            Ok(runs) => {
                if let Some(r) = cf_deploy::first_new_run(&before, &runs) {
                    break r;
                }
            }
            Err(e) => {
                if !json_out {
                    eprintln!("waiting for run list: {e}");
                }
            }
        }
    };
    if !json_out {
        println!(
            "run {}: {} (status {})",
            run.id, run.html_url, run.status
        );
    }

    // Poll the run until it finishes.
    let mut last_status = String::new();
    let mut finished = run;
    loop {
        if !finished.status.is_empty() && finished.status != last_status && !json_out {
            println!(
                "run {} status: {}",
                finished.id,
                if finished.status == "completed" {
                    finished
                        .conclusion
                        .as_deref()
                        .unwrap_or("completed")
                        .to_string()
                } else {
                    finished.status.clone()
                }
            );
            last_status = finished.status.clone();
        }
        if finished.status == "completed" {
            break;
        }
        if started.elapsed().as_secs() >= timeout {
            eprintln!(
                "cf-deploy deploy-github: timed out waiting for run {} (status {})",
                finished.id, finished.status
            );
            return 1;
        }
        sleep_secs(interval);
        match gh_get_run(&repo, finished.id, &token) {
            Ok(r) => finished = r,
            Err(e) => {
                if !json_out {
                    eprintln!("waiting for run {}: {e}", finished.id);
                }
            }
        }
    }

    let conclusion = finished
        .conclusion
        .clone()
        .unwrap_or_else(|| "unknown".to_string());
    if conclusion != "success" {
        eprintln!(
            "cf-deploy deploy-github: run {} concluded {} ({})",
            finished.id, conclusion, finished.html_url
        );
        return 1;
    }

    let mut verified: Option<serde_json::Value> = None;
    let mut changed = false;
    if !no_verify {
        match verify_cf_worker(&worker_name) {
            Ok(v) => {
                changed = before_worker
                    .as_ref()
                    .map(|b| {
                        b.get("modified_on") != v.get("modified_on")
                            || b.get("etag") != v.get("etag")
                    })
                    .unwrap_or(true);
                if !json_out {
                    println!(
                        "verified worker {}: modified_on={} etag={} changed={}",
                        worker_name,
                        v.get("modified_on").and_then(|x| x.as_str()).unwrap_or(""),
                        v.get("etag").and_then(|x| x.as_str()).unwrap_or(""),
                        changed
                    );
                }
                verified = Some(v);
            }
            Err(e) => {
                eprintln!("cf-deploy deploy-github: Cloudflare verification failed: {e}");
                return 1;
            }
        }
    }

    let summary = serde_json::json!({
        "ok": true,
        "repo": format!("{}/{}", repo.0, repo.1),
        "workflow": workflow,
        "ref": gitref,
        "run_id": finished.id,
        "run_url": finished.html_url,
        "conclusion": conclusion,
        "worker": worker_name,
        "worker_before": before_worker,
        "cloudflare": verified,
        "changed": changed,
        "message": format!(
            "deployed {} via {}/{} {}: run {} {}",
            worker_name, repo.0, repo.1, workflow, finished.id, conclusion
        ),
    });
    if json_out {
        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
    } else {
        println!("{}", summary["message"].as_str().unwrap_or("ok"));
    }
    0
}
