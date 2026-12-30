//! Native CLI for the Rust disk-usage tile.
//!
//! Default (or `tile`): read one `kant-tile/1` TileRequest JSON on stdin and
//! write the TileResponse JSON on stdout, like the old Python exec tile.
//! `snapshot`: write the JSON data snapshot used by the wasm Worker/static
//! client. `reports`: write the six Markdown disk-usage reports. `selftest`:
//! quick offline checks.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Map, Value};
use zos_disk_usage::{
    extract_urls, generate_reports, handle_request, load_live_data, report_meta, run_operation,
    NAME, VERSION,
};

fn usage() -> String {
    format!(
        "{NAME} {VERSION}\n\n\
Usage:\n  zos-disk-usage [tile]                         read TileRequest stdin, write TileResponse\n  zos-disk-usage snapshot [--fresh] [--out FILE] write JSON data snapshot\n  zos-disk-usage reports [OUT_DIR] [--paste]      write Markdown reports\n  zos-disk-usage share [options]                 encrypt snapshot, publish to IPFS, create private chat + invite link\n  zos-disk-usage join <invite|link> [--state FILE] [--as NAME]\n  zos-disk-usage read [--state FILE] [--wait SECS]\n  zos-disk-usage fetch [--state FILE] [--cid CID] [--key HEX] [--out FILE] [--include-data]\n  zos-disk-usage invite [--state FILE] [--loader URL]\n  zos-disk-usage selftest                        run offline checks\n\n\
share options: --state FILE --relay URL --loader URL --as NAME --name FILE --fresh --new-room\n\
               --dry-run --no-deploy --cf-root DIR --cf-url URL --ipfs-url URL --out FILE --invite LINK\n\
Env: PGVECTOR_DSN or DATABASE_URL, PSQL, ZOS_DISK_USAGE_CACHE, ZOS_BIN,\n\
     ZOS_DISK_USAGE_CHAT, ZOS_SHARE_STATE, ZOS_SHARE_RELAY, ZOS_SHARE_LOADER,\n\
     IPFS_PUBLIC_ROOT, IPFS_PUBLIC_BASE, KANT_SOPS_REGISTRY, IPFS_URL\n"
    )
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == name {
            return args.get(i + 1).cloned();
        }
        if let Some(rest) = args[i].strip_prefix(&format!("{name}=")) {
            return Some(rest.to_string());
        }
        i += 1;
    }
    None
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn cmd_tile() -> i32 {
    let mut input = String::new();
    if let Err(err) = io::stdin().read_to_string(&mut input) {
        let response = zos_disk_usage::response_json(
            400,
            &format!("bad TileRequest: {err}"),
            "text/plain; charset=utf-8",
        );
        println!("{response}");
        return 0;
    }
    let response = handle_request(&input, None);
    println!("{response}");
    0
}

fn cmd_snapshot(args: &[String]) -> i32 {
    let fresh = flag(args, "--fresh");
    let out = arg_value(args, "--out");
    match load_live_data(fresh) {
        Ok(data) => {
            let text = match serde_json::to_string(&data) {
                Ok(t) => t,
                Err(err) => {
                    eprintln!("snapshot: {err}");
                    return 1;
                }
            };
            match out {
                Some(path) => {
                    let path = PathBuf::from(path);
                    if let Some(parent) = path.parent() {
                        if let Err(err) = std::fs::create_dir_all(parent) {
                            eprintln!("snapshot: {}: {err}", parent.display());
                            return 1;
                        }
                    }
                    if let Err(err) = std::fs::write(&path, format!("{text}\n")) {
                        eprintln!("snapshot: {}: {err}", path.display());
                        return 1;
                    }
                    eprintln!(
                        "snapshot: wrote {} ({} bytes, generated_at={})",
                        path.display(),
                        text.len() + 1,
                        data.get("generated_at").and_then(Value::as_str).unwrap_or("")
                    );
                }
                None => println!("{text}"),
            }
            0
        }
        Err(err) => {
            eprintln!("snapshot: {err}");
            1
        }
    }
}

fn paste_report(
    out_dir: &Path,
    filename: &str,
    title: &str,
    description: &str,
    keywords: &str,
) -> Value {
    let zos_bin = std::env::var("ZOS_BIN").unwrap_or_else(|_| "zos".to_string());
    let path = out_dir.join(filename);
    let output = Command::new(&zos_bin)
        .args([
            "paste",
            "post",
            "--title",
            title,
            "--description",
            description,
            "--keywords",
            keywords,
            "--file",
            path.to_string_lossy().as_ref(),
        ])
        .output();
    let mut item = json!({
        "file": filename,
        "title": title,
        "returncode": -1,
        "stdout": "",
        "stderr": "",
    });
    match output {
        Ok(o) => {
            item["returncode"] = json!(o.status.code().unwrap_or(-1));
            item["stdout"] =
                json!(String::from_utf8_lossy(&o.stdout).trim().to_string());
            item["stderr"] =
                json!(String::from_utf8_lossy(&o.stderr).trim().to_string());
        }
        Err(err) => {
            item["stderr"] = json!(err.to_string());
        }
    }
    eprintln!("{}", item);
    item
}

fn cmd_reports(args: &[String]) -> i32 {
    let do_paste = flag(args, "--paste");
    let out_arg = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| "/tmp/disk-usage-reports".to_string());
    let out_dir = PathBuf::from(out_arg);
    if let Err(err) = std::fs::create_dir_all(&out_dir) {
        eprintln!("reports: {}: {err}", out_dir.display());
        return 1;
    }
    let data = match load_live_data(true) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("reports: {err}");
            return 1;
        }
    };
    let reports = generate_reports(&data);
    for (filename, content) in &reports {
        let path = out_dir.join(filename);
        if let Err(err) = std::fs::write(&path, content) {
            eprintln!("reports: {}: {err}", path.display());
            return 1;
        }
        println!("{} ({} bytes)", path.display(), content.len());
    }
    if do_paste {
        let mut results = Vec::new();
        for (filename, _) in &reports {
            let (title, description, keywords) = report_meta(filename);
            results.push(paste_report(
                &out_dir,
                filename,
                &title,
                &description,
                &keywords,
            ));
        }
        let path = out_dir.join("pastes.json");
        if let Ok(text) = serde_json::to_string_pretty(&Value::Array(results.clone())) {
            let _ = std::fs::write(&path, format!("{text}\n"));
        }
        let failed = results
            .iter()
            .filter(|r| r.get("returncode").and_then(Value::as_i64) != Some(0))
            .count();
        if failed > 0 {
            eprintln!("{failed} paste(s) failed");
            return 1;
        }
    }
    0
}

fn print_json(value: &Value) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{text}"),
        Err(_) => println!("{value}"),
    }
}

fn positional_arg(args: &[String]) -> Option<String> {
    args.iter()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .cloned()
}

fn insert_opt(input: &mut Map<String, Value>, args: &[String], flag_name: &str, key: &str) {
    if let Some(v) = arg_value(args, flag_name) {
        input.insert(key.to_string(), json!(v));
    }
}

fn cmd_share(args: &[String]) -> i32 {
    let mut input = Map::new();
    insert_opt(&mut input, args, "--state", "state");
    insert_opt(&mut input, args, "--relay", "relay");
    insert_opt(&mut input, args, "--loader", "loader");
    insert_opt(&mut input, args, "--page", "page");
    insert_opt(&mut input, args, "--as", "peer");
    insert_opt(&mut input, args, "--peer", "peer");
    insert_opt(&mut input, args, "--name", "name");
    insert_opt(&mut input, args, "--cf-root", "cf_root");
    insert_opt(&mut input, args, "--cf-url", "cf_url");
    insert_opt(&mut input, args, "--ipfs-url", "ipfs_url");
    insert_opt(&mut input, args, "--cf-registry", "cf_registry");
    insert_opt(&mut input, args, "--wrangler", "wrangler");
    insert_opt(&mut input, args, "--cf-token", "cf_token");
    insert_opt(&mut input, args, "--cf-account", "cf_account");
    insert_opt(&mut input, args, "--key", "key");
    insert_opt(&mut input, args, "--nonce", "nonce");
    insert_opt(&mut input, args, "--out", "out");
    insert_opt(&mut input, args, "--invite", "invite");
    if flag(args, "--fresh") {
        input.insert("fresh".into(), json!(true));
    }
    if flag(args, "--new-room") {
        input.insert("new_room".into(), json!(true));
    }
    if flag(args, "--dry-run") {
        input.insert("dry_run".into(), json!(true));
    }
    if flag(args, "--no-deploy") {
        input.insert("deploy".into(), json!(false));
    }
    if let Some(data_path) = arg_value(args, "--data") {
        match std::fs::read_to_string(&data_path)
            .map_err(|e| format!("read {data_path}: {e}"))
            .and_then(|text| {
                serde_json::from_str::<Value>(&text).map_err(|e| format!("parse {data_path}: {e}"))
            }) {
            Ok(value) if value.is_object() => {
                input.insert("data".into(), value);
            }
            Ok(_) => {
                eprintln!("share: --data must be a JSON object");
                return 1;
            }
            Err(err) => {
                eprintln!("share: {err}");
                return 1;
            }
        }
    }
    match run_operation("share", &Value::Object(input).to_string()) {
        Ok(value) => {
            print_json(&value);
            0
        }
        Err(err) => {
            eprintln!("share: {err}");
            1
        }
    }
}

fn cmd_join(args: &[String]) -> i32 {
    let invite = arg_value(args, "--invite")
        .or_else(|| positional_arg(args))
        .unwrap_or_default();
    if invite.trim().is_empty() {
        eprintln!("join: pass an invite link or kzinvite code");
        return 2;
    }
    let mut input = Map::new();
    input.insert("invite".into(), json!(invite));
    insert_opt(&mut input, args, "--state", "state");
    insert_opt(&mut input, args, "--as", "peer");
    insert_opt(&mut input, args, "--peer", "peer");
    insert_opt(&mut input, args, "--loader", "loader");
    match run_operation("join", &Value::Object(input).to_string()) {
        Ok(value) => {
            print_json(&value);
            0
        }
        Err(err) => {
            eprintln!("join: {err}");
            1
        }
    }
}

fn cmd_read(args: &[String]) -> i32 {
    let mut input = Map::new();
    insert_opt(&mut input, args, "--state", "state");
    if let Some(wait) = arg_value(args, "--wait") {
        input.insert("wait".into(), json!(wait));
    }
    match run_operation("read", &Value::Object(input).to_string()) {
        Ok(value) => {
            print_json(&value);
            0
        }
        Err(err) => {
            eprintln!("read: {err}");
            1
        }
    }
}

fn cmd_fetch(args: &[String]) -> i32 {
    let mut input = Map::new();
    insert_opt(&mut input, args, "--state", "state");
    insert_opt(&mut input, args, "--cid", "cid");
    insert_opt(&mut input, args, "--key", "key");
    insert_opt(&mut input, args, "--message", "message");
    insert_opt(&mut input, args, "--name", "name");
    insert_opt(&mut input, args, "--url", "url");
    insert_opt(&mut input, args, "--out", "out");
    insert_opt(&mut input, args, "--sha256", "sha256");
    if flag(args, "--include-data") {
        input.insert("include_data".into(), json!(true));
    }
    if flag(args, "--include-text") {
        input.insert("include_text".into(), json!(true));
    }
    if flag(args, "--stdout") {
        input.insert("stdout".into(), json!(true));
    }
    match run_operation("fetch", &Value::Object(input).to_string()) {
        Ok(value) => {
            print_json(&value);
            0
        }
        Err(err) => {
            eprintln!("fetch: {err}");
            1
        }
    }
}

fn cmd_invite(args: &[String]) -> i32 {
    let mut input = Map::new();
    insert_opt(&mut input, args, "--state", "state");
    insert_opt(&mut input, args, "--loader", "loader");
    insert_opt(&mut input, args, "--page", "page");
    match run_operation("invite", &Value::Object(input).to_string()) {
        Ok(value) => {
            print_json(&value);
            0
        }
        Err(err) => {
            eprintln!("invite: {err}");
            1
        }
    }
}

fn cmd_selftest() -> i32 {
    let mut passed = 0u32;
    let total = 6u32;
    let mut check = |ok: bool, label: &str| {
        if ok {
            passed += 1;
            println!("ok   {label}");
        } else {
            println!("FAIL {label}");
        }
    };

    let data = json!({
        "generated_at": "2026-12-29 12:00 UTC",
        "chroots": [{"chroot": "ci", "slug": "ci", "root": "/r", "entries": 1, "files": 1, "dirs": 0, "symlinks": 0, "bytes": 10}],
        "repos": [{"chroot": "ci", "repo": "github_com__a__b", "files": 1, "bytes": 10}],
        "code": [], "chats": [], "urls": [], "counts": {"plocate_paths": 0}
    });
    let response = handle_request(r#"{"query":{"tab":"projects"}}"#, Some(&data));
    let value: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
    check(value["status"] == 200, "response status 200 from snapshot");
    check(
        value["body"].as_str().map(|b| b.contains("github.com/a/b")).unwrap_or(false),
        "project row links GitHub",
    );
    check(
        extract_urls("x https://example.com/a.,").first().map(String::as_str)
            == Some("https://example.com/a"),
        "extract_urls trims punctuation",
    );
    check(
        generate_reports(&data).len() == 6,
        "generates six Markdown reports",
    );
    let health = zos_disk_usage::disk_usage_health();
    let health_text = unsafe {
        let total = *(health as *const u64) as usize;
        let s = String::from_utf8_lossy(std::slice::from_raw_parts(health.add(8), total - 8)).into_owned();
        zos_disk_usage::disk_usage_free(health, total);
        s
    };
    check(health_text.contains("rust/wasm"), "wasm health payload");
    let state = format!("/tmp/zos-disk-usage-selftest-{}.json", std::process::id());
    let share = run_operation(
        "share",
        &json!({"data": data, "dry_run": true, "state": state}).to_string(),
    );
    check(
        share
            .as_ref()
            .map(|v| {
                v["cid"].as_str().map(|c| c.starts_with("bafkrei")).unwrap_or(false)
                    && v["link"].as_str().map(|l| l.contains("#")).unwrap_or(false)
            })
            .unwrap_or(false),
        "share dry-run returns CID and private-room invite link",
    );

    println!("{passed} / {total} checks passed");
    let _ = io::stdout().flush();
    if passed == total { 0 } else { 1 }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("tile");
    let code = match cmd {
        "tile" | "respond" => cmd_tile(),
        "snapshot" | "data" => cmd_snapshot(&args),
        "reports" => cmd_reports(&args),
        "share" | "capture" => cmd_share(&args),
        "join" => cmd_join(&args),
        "read" | "watch" => cmd_read(&args),
        "fetch" | "pull" => cmd_fetch(&args),
        "invite" => cmd_invite(&args),
        "selftest" => cmd_selftest(),
        "help" | "-h" | "--help" => {
            print!("{}", usage());
            0
        }
        "--version" | "-V" => {
            println!("{NAME} {VERSION}");
            0
        }
        other => {
            eprintln!("{NAME}: unknown command '{other}'\n{}", usage());
            2
        }
    };
    std::process::exit(code);
}
