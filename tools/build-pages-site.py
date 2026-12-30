#!/usr/bin/env python3
"""Build the static Pages site and self-hosted board bundle.

Writes publish/work/ipfs-public-pages-site with:
  - index.html / selfhost.html — unified code/git/chat/issues/comments/likes page
  - selfhost.js, selfhost-data.json — client + embedded source/git snapshot
  - selfhost-files/ — offline git bundle, source archive, deploy guide
  - legacy chat.html/chat.js and root bundles/downloads for compatibility

The live Worker (/report and /artifacts.json) remains the canonical registry.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import html
import io
import json
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path
from urllib.parse import quote

DEFAULT_PUBLIC_BASE = "https://freebuff2-ipfs-public.purple-fire-b881.workers.dev"
CF_BUNDLE_NAME = "ipfs-public-cf-2026-12-21.tar.gz"
RS_BUNDLE_NAME = "freebuff2-ipfs-public-rs-2026-12-21.tar.gz"
GIT_BUNDLE_NAME = "freebuff2-git.bundle"
MAX_TEXT_FILE_BYTES = 300_000


def esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def witness_hex_bytes(data: bytes) -> str:
    out = bytearray()
    for i in range(4):
        h = 0xCBF29CE484222325
        h ^= i
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
        for b in data:
            h ^= b
            h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
        out.extend(h.to_bytes(8, "big"))
    return out.hex()


def field_hex(text: str) -> str:
    return bytes((ord(c) & 0xFF) for c in text).hex()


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


def build_git_bundle(root: Path) -> bytes:
    with tempfile.TemporaryDirectory() as tmp:
        bundle = Path(tmp) / GIT_BUNDLE_NAME
        proc = subprocess.run(
            ["git", "bundle", "create", str(bundle), "HEAD"],
            cwd=root,
            text=True,
            capture_output=True,
        )
        if proc.returncode != 0:
            raise SystemExit(f"git bundle create failed: {proc.stderr.strip()}")
        return bundle.read_bytes()


def git_text(root: Path, *args: str) -> str:
    return subprocess.check_output(["git", *args], cwd=root, text=True).strip()


def repo_url(root: Path) -> str:
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'^repository\s*=\s*"([^"]+)"', text, re.M)
    return match.group(1) if match else "https://github.com/jmikedupont2/freebuff2"


def collect_git_log(root: Path, repo: str) -> list[dict[str, str]]:
    out = git_text(root, "log", "-n", "25", "--format=%H%x1f%an%x1f%aI%x1f%s")
    commits = []
    for line in out.splitlines():
        parts = line.split("\x1f")
        if len(parts) != 4:
            continue
        commit, author, date, subject = parts
        commits.append({
            "hash": commit,
            "short": commit[:12],
            "author": author,
            "date": date,
            "subject": subject,
            "url": f"{repo}/commit/{commit}",
        })
    return commits


def collect_files(root: Path, repo: str, commit: str) -> tuple[list[dict[str, object]], int]:
    raw = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
    paths = sorted(p.decode("utf-8", "replace") for p in raw.split(b"\x00") if p)
    files: list[dict[str, object]] = []
    text_bytes = 0
    for rel in paths:
        path = root / rel
        if not path.is_file():
            continue
        data = path.read_bytes()
        binary = b"\x00" in data[:8000]
        text = ""
        if not binary and len(data) <= MAX_TEXT_FILE_BYTES:
            try:
                text = data.decode("utf-8")
            except UnicodeDecodeError:
                binary = True
        elif not binary:
            binary = True
        entry: dict[str, object] = {
            "path": rel,
            "bytes": len(data),
            "binary": binary,
            "raw_url": f"{repo}/raw/{commit}/{quote(rel, safe='/')}",
        }
        if binary:
            if rel == "assets/ipfs-core.wasm":
                entry["download"] = "ipfs-core.wasm"
            else:
                entry["download"] = entry["raw_url"]
        else:
            entry["content"] = text
            text_bytes += len(data)
        files.append(entry)
    return files, text_bytes


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--root", default=Path(__file__).resolve().parent.parent)
    ap.add_argument("--out", default=None, help="output directory (default publish/work/ipfs-public-pages-site)")
    ap.add_argument("--public-base", default=DEFAULT_PUBLIC_BASE)
    args = ap.parse_args()

    root = Path(args.root).resolve()
    out = Path(args.out).resolve() if args.out else root / "publish" / "work" / "ipfs-public-pages-site"
    base = args.public_base.rstrip("/")
    repo = repo_url(root)

    wasm = (root / "assets" / "ipfs-core.wasm").read_bytes()
    chat_js = (root / "assets" / "chat.js").read_bytes()
    chat_html = (root / "assets" / "chat.html").read_text(encoding="utf-8")
    chat_html = chat_html.replace(
        'window.CHAT_DEFAULT_RELAY = "__DEFAULT_RELAY__";',
        'window.CHAT_DEFAULT_RELAY = "";',
    ).replace(
        '<a href="/">Gateway</a>',
        f'<a href="{esc(base)}/">Live Worker</a>',
    ).replace('src="/chat.js"', 'src="./chat.js"').replace('"/ipfs-core.wasm"', '"./ipfs-core.wasm"')
    guide = (root / "docs" / "DEPLOY_IPFS_GATEWAY_CF.md").read_bytes()
    cf_bundle = build_cf_bundle(root)
    rs_bundle = build_rs_bundle(root)
    git_bundle = build_git_bundle(root)

    commit = git_text(root, "rev-parse", "HEAD")
    commit_short = commit[:12]
    commit_url = f"{repo}/commit/{commit}"
    git_log = collect_git_log(root, repo)
    files, text_bytes = collect_files(root, repo, commit)

    # Deterministic default board room + owner invite for the public board room.
    # The room is already public; the invite only bypasses per-sender post limits
    # on the shared board so static-page mutations sync reliably.
    secret = hashlib.sha256(b"freebuff2:selfhost:board:v1").digest()
    room = witness_hex_bytes(secret)
    relay_url = base + "/relay"
    invite = ":".join([
        field_hex("kzinvite"),
        field_hex(relay_url),
        secret.hex(),
        field_hex("selfhost"),
    ])

    selfhost_js = (root / "assets" / "selfhost.js").read_bytes()
    selfhost_html = (root / "assets" / "selfhost.html").read_text(encoding="utf-8")
    selfhost_html = selfhost_html.replace('src="/selfhost.js"', 'src="./selfhost.js"')
    repo_manager_html = (root / "assets" / "repo-manager.html").read_bytes()
    repo_manager_doc = (root / "docs" / "REPO_MANAGER.md").read_bytes()
    disk_usage_html_path = root / "assets" / "disk-usage.html"
    disk_usage_html = disk_usage_html_path.read_text(encoding="utf-8") if disk_usage_html_path.is_file() else ""
    if disk_usage_html:
        disk_usage_html = (
            disk_usage_html.replace('src="/disk-usage.js"', 'src="./disk-usage.js"')
            .replace('"/disk-usage.wasm"', '"./disk-usage.wasm"')
            .replace('"/disk-usage-data.json"', '"./disk-usage-data.json"')
            .replace('href="/tile/disk-usage"', f'href="{esc(base)}/tile/disk-usage"')
        )

    if out.exists():
        for old in out.iterdir():
            if old.is_dir():
                shutil.rmtree(old)
            else:
                old.unlink()
    out.mkdir(parents=True, exist_ok=True)
    files_dir = out / "selfhost-files"
    files_dir.mkdir(parents=True, exist_ok=True)

    (out / "index.html").write_text(selfhost_html, encoding="utf-8")
    (out / "selfhost.html").write_text(selfhost_html, encoding="utf-8")
    (out / "selfhost.js").write_bytes(selfhost_js)
    (out / "repo-manager.html").write_bytes(repo_manager_html)
    (out / "REPO_MANAGER.md").write_bytes(repo_manager_doc)
    (out / "DEPLOY_IPFS_GATEWAY_CF.md").write_bytes(guide)
    (out / "chat.html").write_text(chat_html, encoding="utf-8")
    (out / "chat.js").write_bytes(chat_js)
    (out / "ipfs-core.wasm").write_bytes(wasm)
    for du_name in ("disk-usage.js", "disk-usage.wasm", "disk-usage-data.json"):
        du_src = root / "assets" / du_name
        if du_src.is_file():
            (out / du_name).write_bytes(du_src.read_bytes())
    if disk_usage_html:
        (out / "disk-usage.html").write_text(disk_usage_html, encoding="utf-8")
    (out / CF_BUNDLE_NAME).write_bytes(cf_bundle)
    (out / RS_BUNDLE_NAME).write_bytes(rs_bundle)

    # Paste tiles generated by tools/publish-paste-tile.py are copied into
    # tiles/<slug>/ so GitHub Pages and the Worker expose them at /tile/<slug>.
    paste_tiles_root = root / "publish" / "paste-tiles"
    tile_records: list[dict[str, object]] = []
    if paste_tiles_root.is_dir():
        for tile_dir in sorted(p for p in paste_tiles_root.iterdir() if p.is_dir()):
            source_html = tile_dir / "index.html"
            if not source_html.is_file():
                continue
            dest = out / "tiles" / tile_dir.name
            dest.mkdir(parents=True, exist_ok=True)
            for name in ("index.html", "report.md", "tile.json"):
                src = tile_dir / name
                if src.is_file():
                    shutil.copy2(src, dest / name)
            meta: dict = {}
            try:
                meta = json.loads((tile_dir / "tile.json").read_text(encoding="utf-8"))
            except Exception:
                pass
            tile_records.append(
                {
                    "name": tile_dir.name,
                    "title": meta.get("title") or tile_dir.name,
                    "description": meta.get("description") or "",
                    "source_paste": meta.get("source_paste") or "",
                    "path": f"tiles/{tile_dir.name}/",
                    "url": f"{base}/tile/{tile_dir.name}",
                }
            )
        (out / "tiles.json").write_text(json.dumps(tile_records, indent=2) + "\n", encoding="utf-8")
        tile_rows = []
        for rec in tile_records:
            paste_id = str(rec.get("source_paste") or "")
            paste_link = (
                f' · <a href="https://solana.solfunmeme.com/pastebin/paste/{quote(paste_id, safe="")}">paste</a>'
                if paste_id
                else ""
            )
            tile_rows.append(
                "<tr>"
                f'<td><a href="./{quote(str(rec["name"]), safe="")}/"><strong>{esc(rec.get("title"))}</strong></a>'
                f'<div class="dim">{esc(rec.get("description") or "")}</div>'
                f'<div class="dim mono">{esc(rec.get("name"))}</div></td>'
                f'<td><a href="./{quote(str(rec["name"]), safe="")}/">tile</a> · <a href="{esc(rec.get("url"))}">worker</a>{paste_link}</td>'
                "</tr>"
            )
        tile_index = f'''<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Paste tiles</title>
<style>body{{font:14px/1.55 system-ui,sans-serif;max-width:960px;margin:2rem auto;padding:0 1rem 3rem;background:#0b0f0c;color:#d6ead6}}a{{color:#7fdcff}}.dim{{color:#8aa08a;font-size:12px}}.mono{{font-family:ui-monospace,monospace}}table{{width:100%;border-collapse:collapse}}th,td{{border-bottom:1px solid #22382a;padding:9px 8px;text-align:left;vertical-align:top}}th{{color:#8aa08a;font-size:11px;text-transform:uppercase}}</style></head>
<body><h1>Paste tiles</h1><p class="dim">{len(tile_records)} tile(s) rendered from Kant pastes · <a href="./tiles.json">JSON</a> · <a href="./">self-hosted board</a></p>
<table><thead><tr><th>Tile</th><th>Open / source</th></tr></thead><tbody>{''.join(tile_rows) or '<tr><td colspan="2" class="dim">No paste tiles yet.</td></tr>'}</tbody></table>
</body></html>
'''
        (out / "tiles" / "index.html").write_text(tile_index, encoding="utf-8")

    (files_dir / GIT_BUNDLE_NAME).write_bytes(git_bundle)
    (files_dir / RS_BUNDLE_NAME).write_bytes(rs_bundle)
    (files_dir / "DEPLOY_IPFS_GATEWAY_CF.md").write_bytes(guide)

    wasm_bytes, wasm_sha = len(wasm), sha256_hex(wasm)
    guide_bytes, guide_sha = len(guide), sha256_hex(guide)
    cf_bytes, cf_sha = len(cf_bundle), sha256_hex(cf_bundle)
    rs_bytes, rs_sha = len(rs_bundle), sha256_hex(rs_bundle)
    git_bundle_sha = sha256_hex(git_bundle)

    data = {
        "service": "freebuff2 self-hosted board",
        "version": 1,
        "generated_at": subprocess.check_output(["date", "-u", "+%Y-%m-%dT%H:%M:%SZ"], text=True).strip(),
        "repo": {
            "url": repo,
            "commit": commit,
            "short": commit_short,
            "commit_url": commit_url,
        },
        "sync": {
            "relay": relay_url,
            "room": room,
            "invite": invite,
            "board": "freebuff2-selfhost-v1",
            "note": "Public board room; changes also stay local and can be shared via URL fragment.",
        },
        "git": {
            "log": git_log,
            "bundle": {
                "path": f"selfhost-files/{GIT_BUNDLE_NAME}",
                "bytes": len(git_bundle),
                "sha256": git_bundle_sha,
            },
            "archive": {
                "path": f"selfhost-files/{RS_BUNDLE_NAME}",
                "bytes": rs_bytes,
                "sha256": rs_sha,
            },
            "guide": {
                "path": "selfhost-files/DEPLOY_IPFS_GATEWAY_CF.md",
                "bytes": guide_bytes,
                "sha256": guide_sha,
            },
            "cf_bundle": {
                "path": CF_BUNDLE_NAME,
                "bytes": cf_bytes,
                "sha256": cf_sha,
            },
        },
        "links": {
            "worker": base + "/",
            "report": base + "/report",
            "artifacts": base + "/artifacts.json",
            "live_chat": base + "/chat",
            "selfhost": base + "/selfhost",
            "repo_manager": base + "/repo-manager",
            "repo_manager_pages": "https://freebuff2-repo-manager.pages.dev/",
            "paste_tiles": base + "/tiles",
        },
        "wasm": {"path": "ipfs-core.wasm", "bytes": wasm_bytes, "sha256": wasm_sha},
        "files": files,
    }
    (out / "selfhost-data.json").write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")

    print(
        json.dumps(
            {
                "out": str(out),
                "pages_url": "https://ipfs-public.pages.dev/",
                "github_pages_url": "https://jmikedupont2.github.io/freebuff2/",
                "board": "index.html",
                "repo_manager_page": "repo-manager.html",
                "wasm_bytes": wasm_bytes,
                "wasm_sha256": wasm_sha,
                "guide_bytes": guide_bytes,
                "guide_sha256": guide_sha,
                "git_bundle": {"bytes": len(git_bundle), "sha256": git_bundle_sha},
                "cf_bundle": {"bytes": cf_bytes, "sha256": cf_sha},
                "rs_bundle": {"bytes": rs_bytes, "sha256": rs_sha},
                "source_files": len(files),
                "source_text_bytes": text_bytes,
                "sync_room": room,
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
