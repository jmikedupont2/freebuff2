//! Reusable private-room encrypted share helper for freebuff2 plugins.
//!
//! It reuses `ipfs-core` for the Kant invite/chat protocol and keeps the same
//! wire formats as `kant-chat` and the browser loader:
//!
//! - invite: `kzinvite:<relay>:<secret>:<peer>` (hex fields, after `#`)
//! - room: `witness(secret)`
//! - chat line: witnessed `kzchat` envelope
//! - encrypted blob: `KZC1 || nonce(24) || ciphertext || tag(16)`
//! - file share: `KZPUB1 <json>` with `cid`, `url`, `key`, `name`, `mime`,
//!   `size`, `sha256`, `cipher_sha256`
//!
//! Only the ciphertext is published (raw CIDv1 in the IPFS Worker assets).
//! The per-file key is posted to the private room as a witnessed chat line.
//! Recipients open the loader link and decrypt in the browser.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub use ipfs_core::{derive_room, parse_invite, parse_room_line};

pub const SEAL_MAGIC: &[u8; 4] = b"KZC1";
pub const SEAL_NONCE_LEN: usize = 24;
pub const KZPUB_PREFIX: &str = "KZPUB1 ";

pub const DEFAULT_RELAY: &str = "https://ipfs-public.jmikedupont2.workers.dev/relay";
pub const DEFAULT_LOADER: &str = "https://ipfs-public.jmikedupont2.workers.dev/loader";
pub const DEFAULT_CF_ROOT: &str = "/mnt/data3/kant/ipfs-public";
pub const DEFAULT_CF_URL: &str = "https://ipfs-public.jmikedupont2.workers.dev";
pub const DEFAULT_CF_REGISTRY: &str = "/mnt/data1/kant/pastebin/.sops/registry.sops.yaml";

// ------------------------------------------------------------------ config

#[derive(Clone, Debug)]
pub struct ShareConfig {
    pub state_path: PathBuf,
    pub relay: String,
    pub page: String,
    pub peer: String,
    pub cf_root: String,
    pub cf_url: String,
    pub cf_registry: String,
    pub ipfs_url: String,
    pub new_room: bool,
    pub dry_run: bool,
    pub deploy: bool,
    pub wrangler: Option<String>,
    pub cf_token: Option<String>,
    pub cf_account: Option<String>,
    pub key_hex: Option<String>,
    pub nonce_hex: Option<String>,
    pub wait_secs: u64,
}

impl Default for ShareConfig {
    fn default() -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|s| !s.trim().is_empty());
        Self {
            state_path: PathBuf::from(
                env("ZOS_SHARE_STATE").unwrap_or_else(|| "/tmp/kant-share-chat.json".to_string()),
            ),
            relay: env("ZOS_SHARE_RELAY")
                .or_else(|| env("KANT_RELAY"))
                .unwrap_or_else(|| DEFAULT_RELAY.to_string()),
            page: env("ZOS_SHARE_LOADER")
                .or_else(|| env("KANT_LOADER"))
                .unwrap_or_else(|| DEFAULT_LOADER.to_string()),
            peer: String::new(),
            cf_root: env("IPFS_PUBLIC_ROOT").unwrap_or_else(|| DEFAULT_CF_ROOT.to_string()),
            cf_url: env("IPFS_PUBLIC_BASE").unwrap_or_else(|| DEFAULT_CF_URL.to_string()),
            cf_registry: env("KANT_SOPS_REGISTRY")
                .unwrap_or_else(|| DEFAULT_CF_REGISTRY.to_string()),
            ipfs_url: env("IPFS_URL").unwrap_or_default(),
            new_room: false,
            dry_run: false,
            deploy: true,
            wrangler: None,
            cf_token: None,
            cf_account: None,
            key_hex: None,
            nonce_hex: None,
            wait_secs: 0,
        }
    }
}

fn arg_str(input: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str))
        .map(str::to_string)
}

fn arg_bool(input: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .find_map(|k| input.get(*k).and_then(Value::as_bool))
}

fn arg_u64(input: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| {
        input.get(*k).and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
    })
}

impl ShareConfig {
    /// Apply common JSON input fields over the environment defaults.
    pub fn from_json(input: &Value) -> Self {
        let mut cfg = Self::default();
        if let Some(v) = arg_str(input, &["state"]) {
            cfg.state_path = PathBuf::from(v);
        }
        if let Some(v) = arg_str(input, &["relay"]) {
            cfg.relay = v;
        }
        if let Some(v) = arg_str(input, &["loader", "page", "origin"]) {
            cfg.page = v;
        }
        if let Some(v) = arg_str(input, &["peer", "as", "sender", "self"]) {
            cfg.peer = v;
        }
        if let Some(v) = arg_str(input, &["cf_root"]) {
            cfg.cf_root = v;
        }
        if let Some(v) = arg_str(input, &["cf_url", "public_base"]) {
            cfg.cf_url = v;
        }
        if let Some(v) = arg_str(input, &["cf_registry"]) {
            cfg.cf_registry = v;
        }
        if let Some(v) = arg_str(input, &["ipfs_url"]) {
            cfg.ipfs_url = v;
        }
        if let Some(v) = arg_str(input, &["wrangler"]) {
            cfg.wrangler = Some(v);
        }
        if let Some(v) = arg_str(input, &["cf_token"]) {
            cfg.cf_token = Some(v);
        }
        if let Some(v) = arg_str(input, &["cf_account"]) {
            cfg.cf_account = Some(v);
        }
        if let Some(v) = arg_str(input, &["key", "key_hex"]) {
            cfg.key_hex = Some(v);
        }
        if let Some(v) = arg_str(input, &["nonce", "nonce_hex"]) {
            cfg.nonce_hex = Some(v);
        }
        if let Some(v) = arg_bool(input, &["new_room", "fresh_room"]) {
            cfg.new_room = v;
        }
        if let Some(v) = arg_bool(input, &["dry_run"]) {
            cfg.dry_run = v;
        }
        if let Some(v) = arg_bool(input, &["deploy"]) {
            cfg.deploy = v;
        }
        if arg_bool(input, &["no_deploy"]).unwrap_or(false) {
            cfg.deploy = false;
        }
        if arg_bool(input, &["local_only"]).unwrap_or(false) {
            cfg.deploy = false;
        }
        if let Some(v) = arg_u64(input, &["wait"]) {
            cfg.wait_secs = v;
        }
        cfg
    }
}

// -------------------------------------------------------------- crypto/CID

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    let out = h.finalize();
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
    out
}

fn base32_lower(bytes: &[u8]) -> String {
    const ALPHA: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::new();
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in bytes {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHA[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHA[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// CIDv1 raw (0x55) with sha2-256 multihash (0x12 0x20), base32 lower.
pub fn raw_cid_v1(data: &[u8]) -> String {
    let mut raw = Vec::new();
    raw.extend(varint(1));
    raw.extend(varint(0x55));
    raw.extend(varint(0x12));
    raw.extend(varint(32));
    raw.extend_from_slice(&{
        let mut h = Sha256::new();
        h.update(data);
        h.finalize()
    });
    format!("b{}", base32_lower(&raw))
}

/// Seal `KZC1 || nonce(24) || ciphertext || tag(16)` with XChaCha20-Poly1305.
pub fn seal_kzc1(key: &[u8], nonce: &[u8], plain: &[u8]) -> Result<Vec<u8>, String> {
    if key.len() != 32 {
        return Err("cipher key must be 32 bytes (64 hex chars)".to_string());
    }
    if nonce.len() != SEAL_NONCE_LEN {
        return Err("seal nonce must be 24 bytes".to_string());
    }
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|e| format!("cipher init: {e}"))?;
    let ct = cipher
        .encrypt(XNonce::from_slice(nonce), plain)
        .map_err(|e| format!("seal encrypt: {e}"))?;
    let mut blob = Vec::with_capacity(4 + SEAL_NONCE_LEN + ct.len());
    blob.extend_from_slice(SEAL_MAGIC);
    blob.extend_from_slice(nonce);
    blob.extend_from_slice(&ct);
    Ok(blob)
}

pub fn open_kzc1(key: &[u8], blob: &[u8]) -> Result<Vec<u8>, String> {
    if key.len() != 32 {
        return Err("cipher key must be 32 bytes (64 hex chars)".to_string());
    }
    if blob.len() < 4 + SEAL_NONCE_LEN + 16 || &blob[..4] != SEAL_MAGIC {
        return Err("sealed blob is not KZC1 (magic/nonce/tag missing)".to_string());
    }
    let nonce = &blob[4..4 + SEAL_NONCE_LEN];
    let ct = &blob[4 + SEAL_NONCE_LEN..];
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|e| format!("cipher init: {e}"))?;
    cipher
        .decrypt(XNonce::from_slice(nonce), ct)
        .map_err(|e| format!("decrypt failed (wrong key or tampered blob): {e}"))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    ipfs_core::bytes_to_hex(bytes)
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    ipfs_core::hex_decode(s)
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            return buf;
        }
    }
    let mut x = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
        ^ ((std::process::id() as u64) << 32);
    for b in &mut buf {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = (x & 0xff) as u8;
    }
    buf
}

pub fn random_hex(n: usize) -> String {
    hex_encode(&random_bytes(n))
}

// ------------------------------------------------------------------ files

fn write_bytes_atomic_mode(path: &Path, data: &[u8], mode: Option<u32>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if mode.is_some() {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode.unwrap_or(0o600));
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|e| format!("open {}: {e}", tmp.display()))?;
        file.write_all(data)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    if let Some(m) = mode {
        set_mode(path, m)?;
    }
    Ok(())
}

pub fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    write_bytes_atomic_mode(path, data, None)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)
        .map_err(|e| format!("stat {}: {e}", path.display()))?
        .permissions();
    perms.set_mode(mode);
    fs::set_permissions(path, perms).map_err(|e| format!("chmod {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

/// Write a private file (mode 0600 on Unix), atomically.
pub fn write_secret_file(path: &Path, data: &[u8]) -> Result<(), String> {
    write_bytes_atomic_mode(path, data, Some(0o600))
}

pub fn find_bin(name: &str) -> Option<String> {
    if name.contains('/') {
        return Path::new(name).exists().then(|| name.to_string());
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join(name);
            if p.exists() {
                return Some(p.display().to_string());
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        for rel in [".nix-profile/bin", ".local/bin"] {
            let p = Path::new(&home).join(rel).join(name);
            if p.exists() {
                return Some(p.display().to_string());
            }
        }
    }
    None
}

// ---------------------------------------------------------------- room state

#[derive(Clone, Debug, Default)]
pub struct RoomState {
    pub self_name: String,
    pub relay: String,
    pub secret: String,
    pub seq: u64,
    pub cursor: u64,
    pub lines: Vec<String>,
}

impl RoomState {
    pub fn blank() -> Self {
        Self::default()
    }

    pub fn secret_bytes(&self) -> Result<Vec<u8>, String> {
        let bytes = hex_decode(&self.secret)
            .ok_or_else(|| "state secret is not valid hex".to_string())?;
        if bytes.is_empty() {
            return Err("state has no room secret: run `share` or `join` first".to_string());
        }
        Ok(bytes)
    }

    pub fn room(&self) -> Result<String, String> {
        derive_room(&self.secret)
            .ok_or_else(|| "state secret is not a valid hex room secret".to_string())
    }

    pub fn invite_code(&self) -> Result<String, String> {
        let secret = self.secret_bytes()?;
        Ok(ipfs_core::encode_invite(
            self.relay.trim_end_matches('/'),
            &secret,
            &self.self_name,
        ))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::blank());
        }
        let text = fs::read_to_string(path)
            .map_err(|e| format!("read state {}: {e}", path.display()))?;
        if text.trim().is_empty() {
            return Ok(Self::blank());
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| format!("parse state {}: {e}", path.display()))?;
        let lines = v
            .get("lines")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            self_name: v
                .get("self")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            relay: v.get("relay").and_then(Value::as_str).unwrap_or("").to_string(),
            secret: v.get("secret").and_then(Value::as_str).unwrap_or("").to_string(),
            seq: v.get("seq").and_then(Value::as_u64).unwrap_or(0),
            cursor: v.get("cursor").and_then(Value::as_u64).unwrap_or(0),
            lines,
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = format!(
            "{}\n",
            serde_json::to_string_pretty(&json!({
                "self": self.self_name,
                "relay": self.relay,
                "secret": self.secret,
                "seq": self.seq,
                "cursor": self.cursor,
                "lines": self.lines,
            }))
            .map_err(|e| format!("serialize state: {e}"))?
        );
        write_secret_file(path, text.as_bytes())
    }
}

fn ingest(state: &mut RoomState, room: &str, line: &str) -> bool {
    if parse_room_line(line, Some(room)).is_none() {
        return false;
    }
    if state.lines.iter().any(|l| l == line) {
        return false;
    }
    state.lines.push(line.to_string());
    true
}

fn chat_view(state: &RoomState, room: &str) -> (Vec<Value>, Vec<Value>) {
    let mut messages = Vec::new();
    let mut files = Vec::new();
    for line in &state.lines {
        let Some(msg) = parse_room_line(line, Some(room)) else {
            continue;
        };
        let text = msg.text;
        if let Some(rest) = text.trim_start().strip_prefix(KZPUB_PREFIX) {
            if let Ok(Value::Object(mut rec)) = serde_json::from_str::<Value>(rest.trim()) {
                let cid_ok = rec
                    .get("cid")
                    .and_then(Value::as_str)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let key_ok = rec
                    .get("key")
                    .and_then(Value::as_str)
                    .map(|k| {
                        k.len() == 64
                            && k.bytes()
                                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    })
                    .unwrap_or(false);
                if cid_ok && key_ok {
                    rec.insert("sender".into(), json!(msg.sender));
                    rec.insert("seq".into(), json!(msg.seq));
                    files.push(Value::Object(rec));
                }
            }
        }
        messages.push(json!({
            "sender": msg.sender,
            "seq": msg.seq,
            "text": text,
            "at": msg.at,
        }));
    }
    (messages, files)
}

// -------------------------------------------------------------------- HTTP

fn curl_get(url: &str, timeout_secs: u64) -> Result<Vec<u8>, String> {
    let timeout = format!("{}", timeout_secs.max(1));
    let out = Command::new("curl")
        .args(["-fsS", "-m", &timeout, url])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("run curl GET {url}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "GET {url} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn curl_get_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    let bytes = curl_get(url, timeout_secs)?;
    String::from_utf8(bytes).map_err(|e| format!("GET {url} returned non-UTF8: {e}"))
}

fn curl_post(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout_secs: u64,
) -> Result<String, String> {
    let timeout = format!("{}", timeout_secs.max(1));
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsS",
        "-m",
        &timeout,
        "-X",
        "POST",
        "-H",
        "content-type: text/plain",
        "--data-binary",
        "@-",
    ]);
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    cmd.arg(url);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("run curl POST {url}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body)
            .map_err(|e| format!("write curl POST {url}: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait curl POST {url}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "POST {url} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("POST {url} returned non-UTF8: {e}"))
}

fn relay_base(relay: &str) -> String {
    relay.trim_end_matches('/').to_string()
}

// ------------------------------------------------------------------ deploy

fn sops_cf_value(registry: &str, key: &str) -> Result<String, String> {
    let sops = find_bin("sops").ok_or_else(|| "sops not found on PATH".to_string())?;
    let mut cmd = Command::new(&sops);
    cmd.args(["-d", "--output-type", "json", registry]);
    if std::env::var_os("SOPS_AGE_KEY_FILE").is_none() {
        if let Some(home) = std::env::var_os("HOME") {
            let p = Path::new(&home).join(".config/sops/age/keys.txt");
            if p.exists() {
                cmd.env("SOPS_AGE_KEY_FILE", p);
            }
        }
    }
    let out = cmd
        .output()
        .map_err(|e| format!("run sops for {registry}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "sops decrypt failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let v: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("parse sops json: {e}"))?;
    v.get("cloudflare")
        .and_then(|c| c.get(key))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("sops registry missing cloudflare.{key}"))
}

fn cf_creds(cfg: &ShareConfig) -> Result<(String, String), String> {
    let env = |k: &str| std::env::var(k).ok().filter(|s| !s.trim().is_empty());
    let mut token = cfg
        .cf_token
        .clone()
        .or_else(|| env("CLOUDFLARE_API_TOKEN"));
    let mut account = cfg
        .cf_account
        .clone()
        .or_else(|| env("CLOUDFLARE_ACCOUNT_ID"));
    if token.is_none() {
        token = Some(sops_cf_value(&cfg.cf_registry, "api_token")?);
    }
    if account.is_none() {
        account = Some(sops_cf_value(&cfg.cf_registry, "account_id")?);
    }
    Ok((token.unwrap(), account.unwrap()))
}

fn deploy_worker(cfg: &ShareConfig, cf_dir: &Path) -> Result<(), String> {
    let wrangler = cfg
        .wrangler
        .clone()
        .or_else(|| find_bin("wrangler"))
        .ok_or_else(|| "wrangler not found (set `wrangler` arg or PATH)".to_string())?;
    let (token, account) = cf_creds(cfg)?;
    let out = Command::new(&wrangler)
        .arg("deploy")
        .current_dir(cf_dir)
        .env("CLOUDFLARE_API_TOKEN", token)
        .env("CLOUDFLARE_ACCOUNT_ID", account)
        .output()
        .map_err(|e| format!("run wrangler deploy: {e}"))?;
    if !out.status.success() {
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let tail: String = msg
            .chars()
            .rev()
            .take(800)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("wrangler deploy failed: {tail}"));
    }
    Ok(())
}

fn utc_now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn update_public_tsv(
    path: &Path,
    cid: &str,
    bytes: usize,
    sha: &str,
    label: &str,
    mime: &str,
) -> Result<(), String> {
    let prefix = format!("{cid}\t");
    let existing = fs::read_to_string(path).unwrap_or_default();
    if existing.lines().any(|l| l.starts_with(&prefix)) {
        return Ok(());
    }
    let now = utc_now_iso();
    let row = format!(
        "{cid}\t{bytes}\t{sha}\t{label}\tfreebuff2\t0\t{mime}\t{now}\t\n",
        label = label.replace(['\t', '\n'], " ")
    );
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
        }
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    file.write_all(row.as_bytes())
        .map_err(|e| format!("append {}: {e}", path.display()))
}

fn verify_public(url: &str, want_sha: &str) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..25 {
        match curl_get(url, 30) {
            Ok(got) if sha256_hex(&got) == want_sha => return Ok(()),
            Ok(got) => last_err = format!("verify mismatch at {url}: got {} bytes", got.len()),
            Err(e) => last_err = e,
        }
        std::thread::sleep(Duration::from_secs(if attempt < 5 { 1 } else { 2 }));
    }
    Err(format!("public verify failed: {last_err}"))
}

fn publish_blob(
    cfg: &ShareConfig,
    cid: &str,
    blob: &[u8],
    cipher_sha: &str,
    mime: &str,
    label: &str,
) -> Result<String, String> {
    let mut url = String::new();
    let has_cf = !cfg.cf_root.trim().is_empty();
    let has_ipfs = !cfg.ipfs_url.trim().is_empty();
    if !has_cf && !has_ipfs {
        return Err("no publish target: set cf_root or ipfs_url".to_string());
    }
    if has_cf {
        let root = Path::new(&cfg.cf_root);
        write_bytes_atomic(&root.join("files").join(cid), blob)?;
        let cf_dir = root.join("cf");
        let assets = cf_dir.join("assets");
        write_bytes_atomic(&assets.join("files").join(cid), blob)?;
        let man_path = assets.join("manifest.json");
        let mut man: BTreeMap<String, Value> = if man_path.exists() {
            fs::read_to_string(&man_path)
                .ok()
                .and_then(|t| serde_json::from_str::<BTreeMap<String, Value>>(&t).ok())
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        man.insert(
            cid.to_string(),
            json!({"type": mime, "bytes": blob.len(), "sha256": cipher_sha}),
        );
        let man_body = serde_json::to_vec(&Value::Object(
            man.into_iter().collect::<serde_json::Map<String, Value>>(),
        ))
        .map_err(|e| format!("serialize manifest: {e}"))?;
        write_bytes_atomic(&man_path, &man_body)?;
        update_public_tsv(&root.join("public.tsv"), cid, blob.len(), cipher_sha, label, mime)?;
        if cfg.deploy {
            deploy_worker(cfg, &cf_dir)?;
        }
        let base = if cfg.cf_url.trim().is_empty() {
            DEFAULT_CF_URL
        } else {
            cfg.cf_url.trim()
        };
        url = format!("{}/ipfs/{}", base.trim_end_matches('/'), cid);
    }
    if has_ipfs {
        let add_url = format!("{}/api/ipfs/add", cfg.ipfs_url.trim_end_matches('/'));
        let resp = curl_post(&add_url, &[], blob, 180)?;
        let v: Value =
            serde_json::from_str(&resp).map_err(|e| format!("parse ipfs add answer: {e}"))?;
        let got = v
            .get("cid")
            .or_else(|| v.get("Cid"))
            .or_else(|| v.get("Hash"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if got != cid {
            return Err(format!(
                "ipfs add CID mismatch: expected {cid}, got {got:?}"
            ));
        }
        if url.is_empty() {
            url = format!("{}/ipfs/{}", cfg.ipfs_url.trim_end_matches('/'), cid);
        }
    }
    if has_cf && cfg.deploy {
        verify_public(&url, cipher_sha)?;
    }
    Ok(url)
}

// ------------------------------------------------------------- operations

/// Encrypt `plain` under a fresh key, publish the ciphertext to IPFS, create or
/// reuse a private room, and post the KZPUB1 key-share line.
pub fn share_payload(
    cfg: &ShareConfig,
    plain: &[u8],
    name: &str,
    mime: &str,
) -> Result<Value, String> {
    let path = &cfg.state_path;
    let old = RoomState::load(path)?;
    let new_room = cfg.new_room || old.secret.is_empty();
    let page = cfg.page.trim_end_matches('#').to_string();
    let mut state = if new_room {
        let relay = if cfg.relay.trim().is_empty() {
            old.relay.clone()
        } else {
            cfg.relay.clone()
        };
        if relay.trim().is_empty() {
            return Err("share needs a relay URL for the private room".to_string());
        }
        let peer = if !cfg.peer.trim().is_empty() {
            cfg.peer.clone()
        } else if !old.self_name.trim().is_empty() {
            old.self_name.clone()
        } else {
            format!("agent-{}", random_hex(4))
        };
        RoomState {
            self_name: if peer.is_empty() {
                format!("agent-{}", random_hex(4))
            } else {
                peer
            },
            relay: relay.trim_end_matches('/').to_string(),
            secret: hex_encode(&random_bytes(32)),
            seq: 0,
            cursor: 0,
            lines: Vec::new(),
        }
    } else {
        let mut s = old;
        if !cfg.peer.trim().is_empty() {
            s.self_name = cfg.peer.clone();
        }
        if s.self_name.trim().is_empty() {
            s.self_name = format!("agent-{}", random_hex(4));
        }
        s
    };
    if state.relay.trim().is_empty() {
        return Err("state has no relay URL".to_string());
    }
    let room = state.room()?;
    let invite = state.invite_code()?;
    let link = format!("{page}#{invite}");

    let key = match &cfg.key_hex {
        Some(hex) => {
            let k = hex_decode(hex).ok_or_else(|| "key must be hex".to_string())?;
            if k.len() != 32 {
                return Err("key must be 32 bytes (64 hex chars)".to_string());
            }
            k
        }
        None => random_bytes(32),
    };
    let nonce = match &cfg.nonce_hex {
        Some(hex) => {
            let n = hex_decode(hex).ok_or_else(|| "nonce must be hex".to_string())?;
            if n.len() != SEAL_NONCE_LEN {
                return Err("nonce must be 24 bytes (48 hex chars)".to_string());
            }
            n
        }
        None => random_bytes(SEAL_NONCE_LEN),
    };
    let blob = seal_kzc1(&key, &nonce, plain)?;
    let cid = raw_cid_v1(&blob);
    let cipher_sha = sha256_hex(&blob);
    let plain_sha = sha256_hex(plain);
    let key_hex = hex_encode(&key);
    let meta = json!({
        "v": 1,
        "cid": cid,
        "key": key_hex,
        "name": name,
        "mime": mime,
        "size": plain.len(),
        "sha256": plain_sha,
        "cipher_sha256": cipher_sha,
        "alg": "xchacha20poly1305",
        "blob": "KZC1",
    });
    let message = format!("{KZPUB_PREFIX}{}", serde_json::to_string(&meta).map_err(|e| e.to_string())?);

    if cfg.dry_run {
        let base = if cfg.cf_url.trim().is_empty() {
            DEFAULT_CF_URL
        } else {
            cfg.cf_url.trim()
        };
        return Ok(json!({
            "ok": true,
            "dry_run": true,
            "plugin": "kant-share",
            "cid": cid,
            "url": format!("{}/ipfs/{}", base.trim_end_matches('/'), cid),
            "key": key_hex,
            "name": name,
            "mime": mime,
            "size": plain.len(),
            "cipher_bytes": blob.len(),
            "sha256": plain_sha,
            "cipher_sha256": cipher_sha,
            "alg": "xchacha20poly1305",
            "prefix": "KZPUB1",
            "message": message,
            "relay": state.relay,
            "page": page,
            "room": room,
            "invite": invite,
            "link": link,
            "state": path.display().to_string(),
            "seq": state.seq + 1,
        }));
    }

    state.save(path)?;
    let mut record = meta;
    let url = publish_blob(cfg, &cid, &blob, &cipher_sha, mime, name)?;
    record["url"] = json!(url);
    let message = format!(
        "{KZPUB_PREFIX}{}",
        serde_json::to_string(&record).map_err(|e| e.to_string())?
    );

    let seq = state.seq + 1;
    let room = state.room()?;
    let invite = state.invite_code()?;
    let line = ipfs_core::encode_chat_line(&room, &state.self_name, seq, &message);
    let post_url = format!("{}/room/{}", relay_base(&state.relay), room);
    let resp = curl_post(
        &post_url,
        &[("x-kant-invite", invite.as_str())],
        line.as_bytes(),
        30,
    )?;
    let ans: Value =
        serde_json::from_str(&resp).map_err(|e| format!("parse relay answer: {e}"))?;
    if ans.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(format!("relay returned not ok: {resp}"));
    }
    state.seq = seq;
    if let Some(c) = ans.get("cursor").and_then(Value::as_u64) {
        state.cursor = c;
    }
    ingest(&mut state, &room, &line);
    state.save(path)?;

    Ok(json!({
        "ok": true,
        "published": true,
        "plugin": "kant-share",
        "cid": cid,
        "url": url,
        "key": key_hex,
        "name": name,
        "mime": mime,
        "size": plain.len(),
        "cipher_bytes": blob.len(),
        "sha256": plain_sha,
        "cipher_sha256": cipher_sha,
        "alg": "xchacha20poly1305",
        "blob": "KZC1",
        "relay": state.relay,
        "page": page,
        "room": room,
        "invite": invite,
        "link": link,
        "state": path.display().to_string(),
        "seq": seq,
        "cursor": state.cursor,
        "message": message,
    }))
}

pub fn join_invite(cfg: &ShareConfig, text: &str) -> Result<Value, String> {
    let invite = parse_invite(text)
        .ok_or_else(|| "no kzinvite invitation found in text".to_string())?;
    let old = RoomState::load(&cfg.state_path)?;
    let peer = if !cfg.peer.trim().is_empty() {
        cfg.peer.clone()
    } else if !old.self_name.trim().is_empty() {
        old.self_name.clone()
    } else {
        format!("guest-{}", random_hex(4))
    };
    let state = RoomState {
        self_name: peer.clone(),
        relay: invite.relay.trim_end_matches('/').to_string(),
        secret: invite.secret.clone(),
        seq: 0,
        cursor: 0,
        lines: Vec::new(),
    };
    state.save(&cfg.state_path)?;
    let page = text
        .split_whitespace()
        .find_map(|w| w.find('#').map(|i| w[..i].to_string()))
        .filter(|p| p.starts_with("http://") || p.starts_with("https://"))
        .unwrap_or_else(|| cfg.page.trim_end_matches('#').to_string());
    let link = format!("{page}#{}", invite.code);
    Ok(json!({
        "ok": true,
        "plugin": "kant-share",
        "room": state.room()?,
        "relay": state.relay,
        "self": peer,
        "peer": invite.peer,
        "page": page,
        "invite": invite.code,
        "link": link,
        "state": cfg.state_path.display().to_string(),
    }))
}

pub fn invite_link(cfg: &ShareConfig) -> Result<Value, String> {
    let state = RoomState::load(&cfg.state_path)?;
    let room = state.room()?;
    let invite = state.invite_code()?;
    let page = cfg.page.trim_end_matches('#').to_string();
    let link = format!("{page}#{invite}");
    Ok(json!({
        "ok": true,
        "plugin": "kant-share",
        "room": room,
        "relay": state.relay,
        "page": page,
        "invite": invite,
        "link": link,
        "state": cfg.state_path.display().to_string(),
    }))
}

pub fn read_room(cfg: &ShareConfig) -> Result<Value, String> {
    let mut state = RoomState::load(&cfg.state_path)?;
    let room = state.room()?;
    if state.relay.trim().is_empty() {
        return Err("state has no relay".to_string());
    }
    let mut url = format!(
        "{}/room/{}?cursor={}",
        relay_base(&state.relay),
        room,
        state.cursor
    );
    let timeout = if cfg.wait_secs > 0 {
        url.push_str(&format!("&wait={}", cfg.wait_secs));
        cfg.wait_secs + 20
    } else {
        20
    };
    let body = curl_get_text(&url, timeout)?;
    let ans: Value = serde_json::from_str(&body).map_err(|e| format!("parse relay read: {e}"))?;
    if ans.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(format!("relay returned not ok: {body}"));
    }
    let lines = ans
        .get("lines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let arrived = lines.len();
    for v in &lines {
        if let Some(line) = v.as_str() {
            ingest(&mut state, &room, line);
        }
    }
    if let Some(c) = ans.get("cursor").and_then(Value::as_u64) {
        state.cursor = c;
    }
    state.save(&cfg.state_path)?;
    let (messages, files) = chat_view(&state, &room);
    Ok(json!({
        "ok": true,
        "plugin": "kant-share",
        "room": room,
        "relay": state.relay,
        "cursor": state.cursor,
        "arrived": arrived,
        "messages": messages,
        "files": files,
        "lines": state.lines,
        "state": cfg.state_path.display().to_string(),
    }))
}

fn parse_kzpub_text(text: &str) -> Option<Value> {
    let rest = text.trim_start().strip_prefix(KZPUB_PREFIX)?;
    let v: Value = serde_json::from_str(rest.trim()).ok()?;
    let cid = v.get("cid").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    let key = v.get("key").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    if cid.is_empty() || key.is_empty() {
        return None;
    }
    Some(v)
}

/// Fetch and decrypt one KZPUB1 share. If `cid`/`key` or `message` are absent,
/// read the room state and choose the matching (or latest) KZPUB1 record.
pub fn fetch_payload(cfg: &ShareConfig, input: &Value) -> Result<(Vec<u8>, Value), String> {
    let mut meta: Option<Value> = None;
    if let (Some(cid), Some(key)) = (
        arg_str(input, &["cid"]),
        arg_str(input, &["key", "key_hex"]),
    ) {
        let mut m = json!({"cid": cid, "key": key});
        if let Some(v) = arg_str(input, &["url"]) {
            m["url"] = json!(v);
        }
        if let Some(v) = arg_str(input, &["name"]) {
            m["name"] = json!(v);
        }
        if let Some(v) = arg_str(input, &["sha256"]) {
            m["sha256"] = json!(v);
        }
        if let Some(v) = arg_str(input, &["cipher_sha256"]) {
            m["cipher_sha256"] = json!(v);
        }
        meta = Some(m);
    } else if let Some(text) = arg_str(input, &["message", "kzpub"]) {
        meta = Some(
            parse_kzpub_text(&text).ok_or_else(|| "message is not a KZPUB1 key share".to_string())?,
        );
    } else {
        let _ = read_room(cfg)?;
        let state = RoomState::load(&cfg.state_path)?;
        let room = state.room()?;
        let want_cid = arg_str(input, &["cid"]);
        let want_name = arg_str(input, &["name"]);
        for line in &state.lines {
            let Some(msg) = parse_room_line(line, Some(&room)) else {
                continue;
            };
            let Some(p) = parse_kzpub_text(&msg.text) else {
                continue;
            };
            if let Some(c) = &want_cid {
                if p.get("cid").and_then(Value::as_str) != Some(c.as_str()) {
                    continue;
                }
            }
            if let Some(n) = &want_name {
                if p.get("name").and_then(Value::as_str) != Some(n.as_str()) {
                    continue;
                }
            }
            meta = Some(p);
        }
    }
    let meta = meta.ok_or_else(|| "no KZPUB1 key-share message found in room state".to_string())?;
    let cid = meta
        .get("cid")
        .and_then(Value::as_str)
        .ok_or_else(|| "KZPUB1 missing cid".to_string())?
        .to_string();
    let key_hex = meta
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| "KZPUB1 missing key".to_string())?
        .to_string();
    let key = hex_decode(&key_hex).ok_or_else(|| "KZPUB1 key is not hex".to_string())?;
    if key.len() != 32 {
        return Err("KZPUB1 key must be 32 bytes (64 hex chars)".to_string());
    }
    let url = arg_str(input, &["url"])
        .or_else(|| meta.get("url").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| format!("{}/ipfs/{}", cfg.cf_url.trim_end_matches('/'), cid));
    let blob = curl_get(&url, 120)?;
    let got_cid = raw_cid_v1(&blob);
    if got_cid != cid {
        return Err(format!(
            "downloaded blob CID mismatch: expected {cid}, got {got_cid}"
        ));
    }
    if let Some(want) = meta.get("cipher_sha256").and_then(Value::as_str) {
        if sha256_hex(&blob) != want {
            return Err("downloaded ciphertext sha256 mismatch".to_string());
        }
    }
    let plain = open_kzc1(&key, &blob)?;
    let plain_sha = sha256_hex(&plain);
    if let Some(want) = arg_str(input, &["sha256"])
        .or_else(|| meta.get("sha256").and_then(Value::as_str).map(str::to_string))
    {
        if plain_sha != want {
            return Err(format!(
                "plaintext sha256 mismatch: expected {want}, got {plain_sha}"
            ));
        }
    }
    let name = arg_str(input, &["name"])
        .or_else(|| meta.get("name").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| cid.clone());
    let meta_json = json!({
        "ok": true,
        "plugin": "kant-share",
        "cid": cid,
        "url": url,
        "name": name,
        "size": plain.len(),
        "sha256": plain_sha,
        "cipher_sha256": meta.get("cipher_sha256"),
        "key": key_hex,
    });
    Ok((plain, meta_json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_roundtrip_and_tamper() {
        let key = [7u8; 32];
        let nonce = [9u8; 24];
        let plain = b"hello private disk data";
        let blob = seal_kzc1(&key, &nonce, plain).unwrap();
        assert_eq!(&blob[..4], b"KZC1");
        assert_eq!(blob.len(), 4 + 24 + plain.len() + 16);
        assert_eq!(open_kzc1(&key, &blob).unwrap(), plain);
        let mut bad = blob.clone();
        bad[30] ^= 1;
        assert!(open_kzc1(&key, &bad).is_err());
        assert!(open_kzc1(&[8u8; 32], &blob).is_err());
    }

    #[test]
    fn raw_cid_matches_known_empty_vector() {
        assert_eq!(raw_cid_v1(b""), "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku");
    }

    #[test]
    fn invite_encodes_and_parses_with_ipfs_core() {
        let secret = [3u8; 32];
        let code = ipfs_core::encode_invite("https://relay.example/relay/", &secret, "alice");
        let invite = parse_invite(&format!("https://loader.example/loader#{code}")).unwrap();
        assert_eq!(invite.relay, "https://relay.example/relay");
        assert_eq!(invite.secret, hex_encode(&secret));
        assert_eq!(invite.peer, "alice");
        assert_eq!(invite.code, code);
        assert_eq!(derive_room(&invite.secret).unwrap(), ipfs_core::witness_hex(&secret));
    }

    #[test]
    fn share_dry_run_builds_kzpub_and_link() {
        let cfg = ShareConfig {
            state_path: PathBuf::from("/tmp/kant-share-test-never-written.json"),
            relay: "https://relay.example/relay".to_string(),
            page: "https://loader.example/loader".to_string(),
            peer: "tester".to_string(),
            dry_run: true,
            key_hex: Some(hex_encode(&[1u8; 32])),
            nonce_hex: Some(hex_encode(&[2u8; 24])),
            ..ShareConfig::default()
        };
        let plain = br#"{"chroots":[]}"#;
        let out = share_payload(&cfg, plain, "disk-usage-data.json", "application/json").unwrap();
        assert_eq!(out["ok"], true);
        assert_eq!(out["dry_run"], true);
        assert!(out["link"].as_str().unwrap().contains("#"));
        assert!(out["cid"].as_str().unwrap().starts_with("bafkrei"));
        let msg = out["message"].as_str().unwrap();
        assert!(msg.starts_with("KZPUB1 "));
        let rec = parse_kzpub_text(msg).unwrap();
        assert_eq!(rec["cid"], out["cid"]);
        assert_eq!(rec["key"], hex_encode(&[1u8; 32]));
        assert!(!cfg.state_path.exists());
    }

    #[test]
    fn room_state_roundtrips_and_is_private() {
        let dir = std::env::temp_dir().join(format!("kant-share-test-{}", std::process::id()));
        let path = dir.join("room.json");
        let state = RoomState {
            self_name: "disk-usage".into(),
            relay: "https://relay.example/relay".into(),
            secret: hex_encode(&[5u8; 32]),
            seq: 2,
            cursor: 4,
            lines: vec!["x".into()],
        };
        state.save(&path).unwrap();
        let got = RoomState::load(&path).unwrap();
        assert_eq!(got.self_name, state.self_name);
        assert_eq!(got.secret, state.secret);
        assert_eq!(got.lines, state.lines);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
