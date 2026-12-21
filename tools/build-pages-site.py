#!/usr/bin/env python3
"""Build the static Cloudflare Pages mirror from the current build.

Copies the built WASM chat client, the deploy guide, and fresh deterministic
source/Worker bundles into publish/work/ipfs-public-pages-site, then renders
index.html with the exact byte counts and SHA-256 hashes of those files.
The live Worker (/report and /artifacts.json) remains the canonical registry.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import html
import io
import json
import shutil
import subprocess
import tarfile
from pathlib import Path

DEFAULT_PUBLIC_BASE = "https://freebuff2-ipfs-public.purple-fire-b881.workers.dev"
CF_BUNDLE_NAME = "ipfs-public-cf-2026-12-21.tar.gz"
RS_BUNDLE_NAME = "freebuff2-ipfs-public-rs-2026-12-21.tar.gz"


def esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def gzip_deterministic(data: bytes) -> bytes:
    out = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0, compresslevel=9) as gz:
        gz.write(data)
    return out.getvalue()


def tar_bytes(entries: list[tuple[str, bytes, int]]) -> bytes:
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as tf:
        for name, data, mode in entries:
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = mode
            info.mtime = 0
            info.uid = 0
            info.gid = 0
            info.uname = ""
            info.gname = ""
            tf.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def build_cf_bundle(root: Path) -> bytes:
    entries: list[tuple[str, bytes, int]] = []
    for rel in ["wrangler.toml", "worker.js", "relay.js", "store.js"]:
        entries.append((f"ipfs-public-cf/{rel}", (root / "cloudflare" / rel).read_bytes(), 0o644))
    for rel in ["loader.html", "loader.js", "loader-sw.js"]:
        entries.append((f"ipfs-public-cf/assets/{rel}", (root / "cloudflare" / "assets" / rel).read_bytes(), 0o644))
    entries.append(("ipfs-public-cf/assets/manifest.json", b"{}\n", 0o644))
    entries.append(("ipfs-public-cf/assets/files/.gitkeep", b"", 0o644))
    entries.append(("ipfs-public-cf/README.md", (root / "README.md").read_bytes(), 0o644))
    return gzip_deterministic(tar_bytes(entries))


def build_rs_bundle(root: Path) -> bytes:
    tar = subprocess.check_output(
        ["git", "archive", "--format=tar", "--prefix=freebuff2-ipfs-public-rs/", "HEAD"],
        cwd=root,
    )
    return gzip_deterministic(tar)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--root", default=Path(__file__).resolve().parent.parent)
    ap.add_argument("--out", default=None, help="output directory (default publish/work/ipfs-public-pages-site)")
    ap.add_argument("--public-base", default=DEFAULT_PUBLIC_BASE)
    args = ap.parse_args()

    root = Path(args.root).resolve()
    out = Path(args.out).resolve() if args.out else root / "publish" / "work" / "ipfs-public-pages-site"
    base = args.public_base.rstrip("/")

    wasm = (root / "assets" / "ipfs-core.wasm").read_bytes()
    chat_js = (root / "assets" / "chat.js").read_bytes()
    chat_html = (root / "assets" / "chat.html").read_text(encoding="utf-8")
    chat_html = chat_html.replace(
        'window.CHAT_DEFAULT_RELAY = "__DEFAULT_RELAY__";',
        'window.CHAT_DEFAULT_RELAY = "";',
    ).replace(
        '<a href="/">Gateway</a>',
        '<a href="https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/">Live Worker</a>',
    )
    guide = (root / "docs" / "DEPLOY_IPFS_GATEWAY_CF.md").read_bytes()
    cf_bundle = build_cf_bundle(root)
    rs_bundle = build_rs_bundle(root)

    if out.exists():
        for old in out.iterdir():
            if old.is_dir():
                shutil.rmtree(old)
            else:
                old.unlink()
    out.mkdir(parents=True, exist_ok=True)
    (out / "DEPLOY_IPFS_GATEWAY_CF.md").write_bytes(guide)
    (out / "chat.html").write_text(chat_html, encoding="utf-8")
    (out / "chat.js").write_bytes(chat_js)
    (out / "ipfs-core.wasm").write_bytes(wasm)
    (out / CF_BUNDLE_NAME).write_bytes(cf_bundle)
    (out / RS_BUNDLE_NAME).write_bytes(rs_bundle)

    wasm_bytes, wasm_sha = len(wasm), sha256_hex(wasm)
    guide_bytes, guide_sha = len(guide), sha256_hex(guide)
    cf_bytes, cf_sha = len(cf_bundle), sha256_hex(cf_bundle)
    rs_bytes, rs_sha = len(rs_bundle), sha256_hex(rs_bundle)

    index = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>IPFS Public + Kant chat — Cloudflare Pages bundle</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{ font: 16px/1.55 system-ui, -apple-system, "Segoe UI", sans-serif; max-width: 880px; margin: 2rem auto; padding: 0 1rem 3rem; background: #0b0f0c; color: #d6ead6; }}
  h1 {{ font-size: 1.6rem; margin-bottom: .25rem; }}
  h2 {{ font-size: 1.15rem; margin-top: 2rem; }}
  a {{ color: #7fdcff; }}
  code, pre {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }}
  code {{ color: #c8ffd0; }}
  pre {{ background: #0d130e; border: 1px solid #22382a; border-radius: 8px; padding: 12px 14px; overflow-x: auto; }}
  .card {{ border: 1px solid #22382a; background: #111812; padding: 14px 16px; border-radius: 10px; margin: 1rem 0; }}
  .muted {{ color: #8aa08a; font-size: 13px; }}
  .button {{ display: inline-block; padding: 8px 13px; margin: 4px 6px 4px 0; border: 1px solid #46b377; border-radius: 6px; color: #eaffea; background: #1d5d39; text-decoration: none; }}
  .button.secondary {{ background: transparent; border-color: #35553f; color: #d6ead6; }}
</style>
</head>
<body>
<h1>IPFS Public + Kant chat on Cloudflare</h1>
<p class="muted">Static friend-ready mirror generated from this build. The live Worker is the canonical deployment:</p>
<div class="card">
  <p>
    <a class="button" href="{esc(base)}/report">Live deployment report</a>
    <a class="button" href="{esc(base)}/artifacts.json">Live artifact registry</a>
    <a class="button secondary" href="{esc(base)}/chat">Live Worker chat</a>
  </p>
  <p class="muted">Worker base: <a href="{esc(base)}/"><code>{esc(base)}</code></a></p>
</div>

<div class="card">
  <p><strong>Read the guide</strong> — Cloudflare Worker deploy, Rust/WASM core, native relay + chat server, zos CLI plugin, and tile server mount:</p>
  <p>
    <a class="button" href="DEPLOY_IPFS_GATEWAY_CF.md">Deploy guide (Markdown)</a>
    <a class="button" href="chat.html">Open static chat client</a>
  </p>
  <p class="muted">Guide SHA-256: <code>{guide_sha}</code> ({guide_bytes} bytes)</p>
</div>

<h2>Download bundles</h2>
<div class="card">
  <p><strong>Rust/WASM source bundle</strong> — current repository snapshot including the Rust core, native gateway/relay/chat server, browser WASM chat client, zos FFI plugin, relay systemd unit, tile mount, and build tooling:</p>
  <p><a class="button" href="{RS_BUNDLE_NAME}">{RS_BUNDLE_NAME}</a></p>
  <p class="muted">{rs_bytes} bytes · SHA-256: <code>{rs_sha}</code></p>
  <p><strong>Cloudflare Worker JS bundle</strong> — current Worker + Durable Object relay + loader assets (empty manifest):</p>
  <p><a class="button secondary" href="{CF_BUNDLE_NAME}">{CF_BUNDLE_NAME}</a></p>
  <p class="muted">{cf_bytes} bytes · SHA-256: <code>{cf_sha}</code></p>
</div>

<h2>Quick start — Rust/WASM relay + chat</h2>
<pre><code># rebuild shared wasm core and native server
tools/build-wasm.sh
cargo build --release --bin ipfs-public

# run gateway + relay + chat UI on :8788
./target/release/ipfs-public serve --bind 127.0.0.1:8788 --assets-dir assets --state-dir ./relay-state
# open http://127.0.0.1:8788/chat

# or run standalone relay on :8787
./target/release/ipfs-public relay --bind 0.0.0.0:8787 --state-dir /var/lib/freebuff2-relay</code></pre>

<h2>Chat client</h2>
<p>
  <a class="button" href="chat.html">Open chat.html</a>
  <span class="muted">Static page at this origin; it loads <code>chat.js</code> and <code>ipfs-core.wasm</code> from here. Enter any relay URL (for example your own <code>https://relay.example.com</code> or <code>https://&lt;worker&gt;.workers.dev/relay</code>) and a room invite / room id.</span>
</p>
<p class="muted">WASM core: <code>ipfs-core.wasm</code> — {wasm_bytes} bytes · SHA-256: <code>{wasm_sha}</code></p>

<h2>What the Rust port includes</h2>
<ul>
  <li><code>crates/ipfs-core</code> — zero-dependency Rust core: witness, room derivation, invite parsing, <code>kzchat</code>/<code>kzat</code> encode+parse, passes; compiled natively and to <code>wasm32-unknown-unknown</code>.</li>
  <li><code>src/bin/ipfs-public.rs</code> — native gateway + relay + chat server and CLI subcommands (<code>witness</code>, <code>room</code>, <code>encode</code>, <code>parse</code>, <code>invite</code>).</li>
  <li><code>assets/chat.html</code> + <code>assets/chat.js</code> — browser chat client calling the WASM core for all protocol work.</li>
  <li><code>crates/zos-ipfs-public</code> — ZOS FFI <code>cdylib</code> plugin exposing the same core.</li>
  <li><code>deploy/freebuff2-relay.service</code> — hardened systemd relay unit with persistent state.</li>
  <li><code>deploy/ipfs-public-tile.mount.json</code> — <code>kant-tile/1</code> mount for <code>/tile/ipfs-public</code>.</li>
</ul>

<h2>Source</h2>
<p class="muted"><a href="https://github.com/jmikedupont2/freebuff2">github.com/jmikedupont2/freebuff2</a> — see <code>docs/DEPLOY_IPFS_GATEWAY_CF.md</code> §9 for Rust/WASM, relay deploy, zos plugin, and tile server instructions.</p>
</body>
</html>
"""
    (out / "index.html").write_text(index, encoding="utf-8")
    print(
        json.dumps(
            {
                "out": str(out),
                "pages_url": "https://ipfs-public.pages.dev/",
                "wasm_bytes": wasm_bytes,
                "wasm_sha256": wasm_sha,
                "guide_bytes": guide_bytes,
                "guide_sha256": guide_sha,
                "cf_bundle": {"bytes": cf_bytes, "sha256": cf_sha},
                "rs_bundle": {"bytes": rs_bytes, "sha256": rs_sha},
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
