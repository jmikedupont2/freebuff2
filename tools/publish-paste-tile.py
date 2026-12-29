#!/usr/bin/env python3
"""Turn a Kant paste into a tile and prepare it for three public targets.

Inputs:
  --paste <id|url>   existing paste to render
  --file <path>      local markdown file (optionally posted with --post)
  --post             post --file to the local Kant pastebin and use that paste
  --name <slug>      tile name (default: derived from title/paste id)

Outputs under publish/paste-tiles/<slug>/:
  index.html         self-contained tile page
  report.md          paste source
  tile.json          kant-tile/1 metadata + target links
  Dockerfile         busybox:httpd image recipe
  mount.json         live tile mount document for the local tile server
  oci/               daemonless OCI image layout (when a static busybox is found)

Targets staged locally:
  cloudflare         cloudflare/assets/paste-tiles/<slug>/...
  github             publish/paste-tiles/<slug>/... (copied into Pages by build-pages-site.py)
  dockerhub          oci/ layout ready for skopeo copy, plus Dockerfile

Without --publish only local staging/building happens. With --publish:
  cloudflare         runs wrangler deploy with SOPS credentials
  github             commits the tile files to main via the GitHub API (triggers Pages/Worker CI)
  dockerhub          copies the OCI layout to Docker Hub with skopeo
"""

from __future__ import annotations

import argparse
import base64
import datetime as dt
import gzip
import hashlib
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TILE_SCRIPT = Path(__file__).with_name("paste-tile.py")


def load_paste_tile_module():
    spec = importlib.util.spec_from_file_location("paste_tile", TILE_SCRIPT)
    module = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    spec.loader.exec_module(module)
    return module


tile = load_paste_tile_module()

DEFAULT_PASTEBIN_BASE = "http://127.0.0.1:8090"
PUBLIC_BASE = "https://freebuff2-ipfs-public.purple-fire-b881.workers.dev"
PAGES_BASE = "https://jmikedupont2.github.io/freebuff2"
REPO_DEFAULT = "jmikedupont2/freebuff2"
SOPS_REGISTRY = os.environ.get("KANT_SOPS_REGISTRY", "/mnt/data1/kant/pastebin/.sops/registry.sops.yaml")


def slugify(value: str, fallback: str = "paste-tile") -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", (value or "").lower()).strip("-")
    slug = re.sub(r"-{2,}", "-", slug)[:63].strip("-")
    return slug or fallback


def parse_paste_ref(value: str) -> str:
    value = (value or "").strip()
    if not value:
        return ""
    if value.startswith("http://") or value.startswith("https://"):
        path = urllib.parse.urlparse(value).path.rstrip("/")
        return path.rsplit("/", 1)[-1]
    return value.rstrip("/").rsplit("/", 1)[-1]


def post_paste(args) -> dict:
    if not args.file:
        raise SystemExit("publish-paste-tile: --post requires --file")
    cmd = [
        "zos",
        "paste",
        "post",
        "--file",
        str(args.file),
    ]
    if args.title:
        cmd += ["--title", args.title]
    if args.description:
        cmd += ["--description", args.description]
    if args.keywords:
        cmd += ["--keywords", args.keywords]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        raise SystemExit(f"publish-paste-tile: zos paste post failed: {proc.stderr.strip() or proc.stdout.strip()}")
    text = proc.stdout.strip()
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        raise SystemExit(f"publish-paste-tile: could not parse paste JSON: {text[:300]}")


def post_live_tile_paste(title: str, description: str, keywords: str, content: str, mount: dict, tile_dir: Path) -> dict:
    """Post a paste carrying the tile mount document so the paste page renders live."""
    live_path = tile_dir / "live-paste.md"
    body = (
        content.rstrip()
        + "\n\nLIVE TILE MOUNT DOCUMENT\n------------------------\n"
        + "The JSON below is the kant-tile/1 mount document embedded in this paste;\n"
        + "the pastebin renders it live above this text and keeps the report as source text.\n\n"
        + json.dumps(mount, indent=2)
    )
    live_path.write_text(body, encoding="utf-8")
    cmd = [
        "zos",
        "paste",
        "post",
        "--title",
        f"{title} — live tile",
        "--description",
        description,
        "--keywords",
        keywords,
        "--file",
        str(live_path),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        raise SystemExit(f"publish-paste-tile: live tile paste failed: {proc.stderr.strip() or proc.stdout.strip()}")
    try:
        return json.loads(proc.stdout.strip())
    except json.JSONDecodeError:
        raise SystemExit(f"publish-paste-tile: could not parse live paste JSON: {proc.stdout.strip()[:300]}")


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write_oci_layout(tile_dir: Path, slug: str, tag: str, busybox: Path, meta: dict) -> Path:
    """Build a minimal OCI image that serves the tile with busybox httpd."""
    oci = tile_dir / "oci"
    if oci.exists():
        shutil.rmtree(oci)
    blobs = oci / "blobs" / "sha256"
    blobs.mkdir(parents=True, exist_ok=True)

    now = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    tar_buf = io.BytesIO()
    with tarfile.open(fileobj=tar_buf, mode="w") as tf:
        entries = [
            ("bin/busybox", busybox.read_bytes(), 0o755),
            ("srv/index.html", (tile_dir / "index.html").read_bytes(), 0o644),
            ("srv/report.md", (tile_dir / "report.md").read_bytes(), 0o644),
            ("srv/tile.json", (tile_dir / "tile.json").read_bytes(), 0o644),
        ]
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
    layer_tar = tar_buf.getvalue()
    gz_buf = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=gz_buf, mtime=0, compresslevel=9) as gz:
        gz.write(layer_tar)
    layer_blob = gz_buf.getvalue()
    diff_id = "sha256:" + hashlib.sha256(layer_tar).hexdigest()
    layer_digest = hashlib.sha256(layer_blob).hexdigest()
    (blobs / layer_digest).write_bytes(layer_blob)

    config = {
        "architecture": "amd64",
        "os": "linux",
        "created": now,
        "config": {
            "Cmd": ["/bin/busybox", "httpd", "-f", "-p", "8080", "-h", "/srv"],
            "WorkingDir": "/srv",
            "ExposedPorts": {"8080/tcp": {}},
            "Labels": {
                "org.opencontainers.image.title": meta["title"],
                "org.opencontainers.image.description": meta.get("description", ""),
                "org.opencontainers.image.source": meta.get("paste_url", ""),
                "org.opencontainers.image.created": now,
            },
        },
        "rootfs": {"type": "layers", "diff_ids": [diff_id]},
        "history": [{"created": now, "created_by": "freebuff2 publish-paste-tile"}],
    }
    config_blob = json.dumps(config, separators=(",", ":"), sort_keys=True).encode("utf-8")
    config_digest = hashlib.sha256(config_blob).hexdigest()
    (blobs / config_digest).write_bytes(config_blob)

    manifest = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {
            "mediaType": "application/vnd.oci.image.config.v1+json",
            "digest": "sha256:" + config_digest,
            "size": len(config_blob),
        },
        "layers": [
            {
                "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
                "digest": "sha256:" + layer_digest,
                "size": len(layer_blob),
            }
        ],
    }
    manifest_blob = json.dumps(manifest, separators=(",", ":"), sort_keys=True).encode("utf-8")
    manifest_digest = hashlib.sha256(manifest_blob).hexdigest()
    (blobs / manifest_digest).write_bytes(manifest_blob)

    index = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.index.v1+json",
        "manifests": [
            {
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "digest": "sha256:" + manifest_digest,
                "size": len(manifest_blob),
                "annotations": {"org.opencontainers.image.ref.name": tag},
                "platform": {"architecture": "amd64", "os": "linux"},
            }
        ],
    }
    (oci / "index.json").write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8")
    (oci / "oci-layout").write_text('{"imageLayoutVersion":"1.0.0"}\n', encoding="utf-8")
    return oci


def find_static_busybox() -> Path | None:
    env = os.environ.get("PASTE_TILE_BUSYBOX")
    if env:
        p = Path(env)
        return p if p.is_file() else None
    candidates = sorted(Path("/nix/store").glob("*-busybox-static-*musl*/bin/busybox"))
    if candidates:
        return candidates[0]
    if shutil.which("nix"):
        proc = subprocess.run(
            [
                "nix",
                "build",
                "--impure",
                "--no-link",
                "--print-out-paths",
                "--expr",
                'let pkgs = import (builtins.getFlake "nixpkgs") { system = "x86_64-linux"; }; in pkgs.pkgsStatic.busybox',
            ],
            capture_output=True,
            text=True,
        )
        if proc.returncode == 0:
            for line in proc.stdout.splitlines():
                p = Path(line.strip()) / "bin" / "busybox"
                if p.is_file():
                    return p
    return None


def refresh_cloudflare_tile_index() -> None:
    root_tiles = ROOT / "publish" / "paste-tiles"
    records: list[dict] = []
    if root_tiles.is_dir():
        for tile_dir in sorted(p for p in root_tiles.iterdir() if p.is_dir()):
            if not (tile_dir / "index.html").is_file():
                continue
            meta: dict = {}
            try:
                meta = json.loads((tile_dir / "tile.json").read_text(encoding="utf-8"))
            except Exception:
                pass
            records.append(
                {
                    "name": tile_dir.name,
                    "title": meta.get("title") or tile_dir.name,
                    "description": meta.get("description") or "",
                    "source_paste": meta.get("source_paste") or "",
                    "path": f"tile/{tile_dir.name}",
                    "url": f"{PUBLIC_BASE}/tile/{tile_dir.name}",
                }
            )
    index_path = ROOT / "cloudflare" / "assets" / "paste-tiles.json"
    index_path.parent.mkdir(parents=True, exist_ok=True)
    index_path.write_text(json.dumps(records, indent=2) + "\n", encoding="utf-8")
    rows = []
    for rec in records:
        slug = rec["name"]
        paste = rec.get("source_paste") or ""
        paste_link = (
            f' · <a href="https://solana.solfunmeme.com/pastebin/paste/{urllib.parse.quote(paste)}">paste</a>'
            if paste
            else ""
        )
        rows.append(
            "<tr>"
            f'<td><a href="/tile/{slug}"><strong>{slug}</strong></a><div class="dim">{rec.get("description", "")}</div></td>'
            f'<td><a href="/tile/{slug}">tile</a> · <a href="https://solana.solfunmeme.com/pastebin/tile/{slug}/">pastebin</a>{paste_link}</td>'
            "</tr>"
        )
    html_index = (
        '<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">'
        "<title>Paste tiles</title><style>body{font:14px/1.55 system-ui,sans-serif;max-width:960px;margin:2rem auto;padding:0 1rem 3rem;background:#0b0f0c;color:#d6ead6}"
        "a{color:#7fdcff}.dim{color:#8aa08a;font-size:12px}table{width:100%;border-collapse:collapse}th,td{border-bottom:1px solid #22382a;padding:9px 8px;text-align:left;vertical-align:top}"
        "th{color:#8aa08a;font-size:11px;text-transform:uppercase}</style></head><body><h1>Paste tiles</h1>"
        f'<p class="dim">{len(records)} tile(s) · <a href="/paste-tiles.json">JSON</a> · <a href="/selfhost">self-hosted board</a></p>'
        f'<table><thead><tr><th>Tile</th><th>Open / source</th></tr></thead><tbody>{"".join(rows)}</tbody></table>'
        "</body></html>\n"
    )
    tile_html_path = ROOT / "cloudflare" / "assets" / "paste-tiles" / "index.html"
    tile_html_path.parent.mkdir(parents=True, exist_ok=True)
    tile_html_path.write_text(html_index, encoding="utf-8")


def stage_cloudflare(tile_dir: Path, slug: str) -> Path:
    dest = ROOT / "cloudflare" / "assets" / "paste-tiles" / slug
    if dest.exists():
        shutil.rmtree(dest)
    dest.mkdir(parents=True, exist_ok=True)
    for name in ("index.html", "report.md", "tile.json"):
        shutil.copy2(tile_dir / name, dest / name)
    refresh_cloudflare_tile_index()
    return dest


def github_repo() -> str:
    env = os.environ.get("GITHUB_REPOSITORY")
    if env:
        return env
    try:
        url = subprocess.check_output(["git", "remote", "get-url", "origin"], cwd=ROOT, text=True).strip()
    except Exception:
        return REPO_DEFAULT
    m = re.search(r"github\.com[:/]([^/]+/[^/.]+)", url)
    return m.group(1) if m else REPO_DEFAULT


def publish_github(tile_dir: Path, slug: str) -> str:
    """Create one commit on main via the GitHub Git Data API, triggering CI/Pages."""
    repo = github_repo()
    branch = os.environ.get("PASTE_TILE_GITHUB_BRANCH", "main")
    files = ["index.html", "report.md", "tile.json", "mount.json"]
    existing = ["Dockerfile"]
    files += [f for f in existing if (tile_dir / f).is_file()]

    def gh_api(method: str, endpoint: str, payload: dict | None = None):
        cmd = ["gh", "api", "--method", method, endpoint]
        data = None
        if payload is not None:
            cmd += ["--input", "-"]
            data = json.dumps(payload)
        proc = subprocess.run(cmd, input=data, capture_output=True, text=True)
        if proc.returncode != 0:
            raise SystemExit(f"publish-paste-tile: gh api {method} {endpoint} failed: {proc.stderr.strip()}")
        return json.loads(proc.stdout) if proc.stdout.strip() else {}

    ref = gh_api("GET", f"repos/{repo}/git/ref/heads/{branch}")
    parent_sha = ref["object"]["sha"]
    commit = gh_api("GET", f"repos/{repo}/git/commits/{parent_sha}")
    blobs = []
    for name in files:
        data = (tile_dir / name).read_bytes()
        blob = gh_api(
            "POST",
            f"repos/{repo}/git/blobs",
            {"content": base64.b64encode(data).decode("ascii"), "encoding": "base64"},
        )
        blobs.append(
            {
                "path": f"publish/paste-tiles/{slug}/{name}",
                "mode": "100644",
                "type": "blob",
                "sha": blob["sha"],
            }
        )
    tree = gh_api(
        "POST",
        f"repos/{repo}/git/trees",
        {"base_tree": commit["tree"]["sha"], "tree": blobs},
    )
    new_commit = gh_api(
        "POST",
        f"repos/{repo}/git/commits",
        {
            "message": f"Publish paste tile {slug}\n\nGenerated from a Kant paste by tools/publish-paste-tile.py.",
            "tree": tree["sha"],
            "parents": [parent_sha],
        },
    )
    gh_api("PATCH", f"repos/{repo}/git/refs/heads/{branch}", {"sha": new_commit["sha"]})
    return f"https://github.com/{repo}/commit/{new_commit['sha']}"


def dockerhub_user() -> str:
    env = os.environ.get("DOCKERHUB_USER")
    if env:
        return env
    cfg = Path(os.path.expanduser("~/.docker/config.json"))
    try:
        data = json.loads(cfg.read_text(encoding="utf-8"))
        for key, val in (data.get("auths") or {}).items():
            if "index.docker.io" in key or "docker.io" in key:
                auth = val.get("auth")
                if auth:
                    return base64.b64decode(auth).decode("utf-8").split(":", 1)[0]
    except Exception:
        pass
    raise SystemExit("publish-paste-tile: set DOCKERHUB_USER or log in with docker login")


def publish_dockerhub(oci_dir: Path, slug: str, tag: str) -> str:
    user = dockerhub_user()
    repo = os.environ.get("DOCKERHUB_REPOSITORY") or f"{user}/freebuff2-paste-tiles"
    dest = f"docker://docker.io/{repo}:{tag}"
    cmd = ["skopeo", "copy"]
    authfile = Path(os.path.expanduser("~/.docker/config.json"))
    if authfile.is_file():
        cmd += ["--dest-authfile", str(authfile)]
    cmd += [f"oci:{oci_dir}:{tag}", dest]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        raise SystemExit(f"publish-paste-tile: skopeo copy failed: {proc.stderr.strip() or proc.stdout.strip()}")
    return f"https://hub.docker.com/r/{repo}/tags?name={urllib.parse.quote(tag)}"


def deploy_cloudflare() -> str:
    wrangler = shutil.which("wrangler")
    if not wrangler:
        raise SystemExit("publish-paste-tile: wrangler not found")
    token = subprocess.check_output(
        ["sops", "-d", "--extract", '["cloudflare"]["api_token"]', SOPS_REGISTRY],
        text=True,
    ).strip()
    account = subprocess.check_output(
        ["sops", "-d", "--extract", '["cloudflare"]["account_id"]', SOPS_REGISTRY],
        text=True,
    ).strip()
    env = dict(os.environ)
    env["CLOUDFLARE_API_TOKEN"] = token
    env["CLOUDFLARE_ACCOUNT_ID"] = account
    proc = subprocess.run(
        [wrangler, "deploy", "--config", "wrangler.toml"],
        cwd=ROOT / "cloudflare",
        env=env,
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise SystemExit(f"publish-paste-tile: wrangler deploy failed: {proc.stderr.strip() or proc.stdout.strip()}")
    return PUBLIC_BASE + "/tile/" + slug


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--paste", help="existing paste id or URL")
    ap.add_argument("--file", help="markdown file to render")
    ap.add_argument("--post", action="store_true", help="post --file to the pastebin first")
    ap.add_argument("--name", help="tile slug")
    ap.add_argument("--title", help="tile title")
    ap.add_argument("--description", default="", help="tile description")
    ap.add_argument("--keywords", default="paste,tile,publish,cloudflare,github,dockerhub")
    ap.add_argument("--targets", default="cloudflare,github,dockerhub")
    ap.add_argument("--publish", action="store_true", help="execute external cloudflare/github/dockerhub publishes")
    ap.add_argument("--live-paste", action="store_true", help="post the report + kant-tile/1 mount as a live-tile paste")
    ap.add_argument("--install-local-tile", action="store_true", help="install mount.json into the local tile mounts dir")
    ap.add_argument("--local-mounts", default="/mnt/data3/kant/pastebin-cidrefs/tiles/mounts")
    ap.add_argument("--docker-tag", help="Docker tag (default: tile slug)")
    ap.add_argument("--pastebin-base", default=os.environ.get("PASTEBIN_BASE", DEFAULT_PASTEBIN_BASE))
    ap.add_argument("--out-dir", default=str(ROOT / "publish" / "paste-tiles"))
    args = ap.parse_args()

    if not args.paste and not args.file:
        ap.error("provide --paste <id|url> or --file <path>")
    targets = [t.strip().lower() for t in args.targets.split(",") if t.strip()]
    for target in targets:
        if target not in {"cloudflare", "github", "dockerhub"}:
            ap.error(f"unknown target: {target}")

    paste_meta: dict = {}
    if args.post:
        paste_meta = post_paste(args)
        print(f"posted paste: {paste_meta.get('id')} cid={paste_meta.get('cid') or paste_meta.get('ipfs_cid')}", file=sys.stderr)
    elif args.paste:
        # Accept a full paste URL and parse its id; metadata is optional.
        args.paste = parse_paste_ref(args.paste)

    paste_id = parse_paste_ref(args.paste or paste_meta.get("id", ""))
    if paste_id:
        content = tile.fetch_paste(paste_id, args.pastebin_base)
    else:
        content = Path(args.file).read_text(encoding="utf-8")
    if args.file and args.post and not paste_id:
        paste_id = str(paste_meta.get("id", ""))

    title = args.title or paste_meta.get("title") or tile.derive_title(content)
    slug = slugify(args.name or title or paste_id)
    tag = args.docker_tag or slug
    description = args.description or paste_meta.get("description") or title
    paste_url = f"{args.pastebin_base.rstrip('/')}/paste/{paste_id}" if paste_id else ""
    source_cid = paste_meta.get("cid") or paste_meta.get("ipfs_cid") or ""
    if paste_id and not source_cid:
        try:
            with urllib.request.urlopen(
                args.pastebin_base.rstrip("/") + "/api/pastes?limit=200", timeout=10
            ) as resp:
                rows = json.load(resp)
            for row in rows if isinstance(rows, list) else []:
                if row.get("id") == paste_id:
                    source_cid = row.get("cid") or row.get("ipfs_cid") or ""
                    break
        except Exception:
            pass

    tile_dir = Path(args.out_dir).resolve() / slug
    tile_dir.mkdir(parents=True, exist_ok=True)
    (tile_dir / "report.md").write_text(content, encoding="utf-8")

    extra_links = [
        ("cloudflare tile", f"{PUBLIC_BASE}/tile/{slug}"),
        ("github pages tile", f"{PAGES_BASE}/tiles/{slug}/"),
    ]
    page = tile.render_page(
        title,
        content,
        source_paste=paste_id,
        source_cid=source_cid,
        paste_base=args.pastebin_base,
        extra_links=extra_links,
    )
    (tile_dir / "index.html").write_text(page, encoding="utf-8")

    repo_tools = ROOT / "tools" / "paste-tile.py"
    tile_command = ["/usr/bin/python3", str(repo_tools), "--title", title]
    if paste_id:
        tile_command += ["--paste", paste_id]
    else:
        tile_command += ["--file", str(Path(args.file).resolve())]
    mount = {
        "protocol": "kant-tile/1",
        "name": slug,
        "title": title,
        "version": "0.1.0",
        "description": description,
        "provider": {
            "kind": "exec",
            "command": tile_command,
            "timeout_ms": 15000,
        },
        "tags": [t.strip() for t in args.keywords.split(",") if t.strip()],
        "source": f"paste:{paste_id}" if paste_id else f"file:{args.file}",
    }
    (tile_dir / "mount.json").write_text(json.dumps(mount, indent=2) + "\n", encoding="utf-8")

    dockerfile = "\n".join(
        [
            "FROM busybox:1.37",
            "COPY index.html report.md tile.json /srv/",
            "WORKDIR /srv",
            "EXPOSE 8080",
            'CMD ["/bin/busybox", "httpd", "-f", "-p", "8080", "-h", "/srv"]',
            "",
        ]
    )
    (tile_dir / "Dockerfile").write_text(dockerfile, encoding="utf-8")

    targets_meta: dict = {}
    if "cloudflare" in targets:
        targets_meta["cloudflare"] = {
            "staged": str((ROOT / "cloudflare" / "assets" / "paste-tiles" / slug).relative_to(ROOT)),
            "url": f"{PUBLIC_BASE}/tile/{slug}",
        }
    if "github" in targets:
        targets_meta["github"] = {
            "staged": str(tile_dir.relative_to(ROOT)),
            "url": f"{PAGES_BASE}/tiles/{slug}/",
            "pages_build": "tools/build-pages-site.py copies publish/paste-tiles/*/ to tiles/*/",
        }
    if "dockerhub" in targets:
        targets_meta["dockerhub"] = {"dockerfile": "Dockerfile", "tag": tag}

    tile_meta = {
        "protocol": "kant-tile/1",
        "name": slug,
        "title": title,
        "version": "0.1.0",
        "description": description,
        "source_paste": paste_id,
        "paste_url": paste_url,
        "paste_cid": source_cid,
        "generated_at": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "local_tile": f"http://127.0.0.1:8090/tile/{slug}",
        "targets": targets_meta,
    }
    (tile_dir / "tile.json").write_text(json.dumps(tile_meta, indent=2) + "\n", encoding="utf-8")

    cloudflare_dest: Path | None = None
    if "cloudflare" in targets:
        cloudflare_dest = stage_cloudflare(tile_dir, slug)
    if "dockerhub" in targets:
        busybox = find_static_busybox()
        if busybox:
            oci = write_oci_layout(
                tile_dir,
                slug,
                tag,
                busybox,
                {
                    "title": title,
                    "description": description,
                    "paste_url": paste_url,
                },
            )
            targets_meta["dockerhub"].update(
                {
                    "oci": str(oci.relative_to(ROOT)),
                    "tag": tag,
                    "busybox": str(busybox),
                }
            )
        else:
            targets_meta["dockerhub"]["error"] = "static busybox not found; Dockerfile still usable with docker build"
        tile_meta["targets"] = targets_meta
        (tile_dir / "tile.json").write_text(json.dumps(tile_meta, indent=2) + "\n", encoding="utf-8")
        if cloudflare_dest is not None:
            shutil.copy2(tile_dir / "tile.json", cloudflare_dest / "tile.json")

    if args.install_local_tile:
        mount_dir = Path(args.local_mounts)
        if mount_dir.is_dir():
            shutil.copy2(tile_dir / "mount.json", mount_dir / f"{slug}.json")
            print(f"installed local tile mount: {mount_dir / (slug + '.json')}", file=sys.stderr)
            index_mount = ROOT / "deploy" / "paste-tiles.tile.mount.json"
            if index_mount.is_file():
                shutil.copy2(index_mount, mount_dir / "paste-tiles.json")
                print(f"installed local tile index mount: {mount_dir / 'paste-tiles.json'}", file=sys.stderr)
        else:
            print(f"local mounts dir missing: {mount_dir}", file=sys.stderr)

    if args.live_paste:
        live_meta = post_live_tile_paste(title, description, args.keywords, content, mount, tile_dir)
        live_id = live_meta.get("id", "")
        live_cid = live_meta.get("cid") or live_meta.get("ipfs_cid") or ""
        tile_meta["live_paste"] = {
            "id": live_id,
            "cid": live_cid,
            "url": f"{args.pastebin_base.rstrip('/')}/paste/{live_id}",
            "permalink": live_meta.get("permalink") or f"/paste/{live_id}",
            "tile_url": f"http://127.0.0.1:8090/tile/{slug}",
        }
        (tile_dir / "tile.json").write_text(json.dumps(tile_meta, indent=2) + "\n", encoding="utf-8")
        if cloudflare_dest is not None:
            shutil.copy2(tile_dir / "tile.json", cloudflare_dest / "tile.json")
        print(f"posted live tile paste: {live_id} cid={live_cid}", file=sys.stderr)

    if args.publish:
        if "cloudflare" in targets:
            targets_meta["cloudflare"]["published_url"] = deploy_cloudflare()
        if "github" in targets:
            targets_meta["github"]["commit_url"] = publish_github(tile_dir, slug)
        if "dockerhub" in targets:
            oci = targets_meta["dockerhub"].get("oci")
            if not oci:
                raise SystemExit("publish-paste-tile: OCI layout missing; cannot push to Docker Hub")
            targets_meta["dockerhub"]["published_url"] = publish_dockerhub(ROOT / oci, slug, tag)
        tile_meta["targets"] = targets_meta
        (tile_dir / "tile.json").write_text(json.dumps(tile_meta, indent=2) + "\n", encoding="utf-8")
        if cloudflare_dest is not None:
            shutil.copy2(tile_dir / "tile.json", cloudflare_dest / "tile.json")

    record = {
        "name": slug,
        "title": title,
        "source_paste": paste_id,
        "paste_url": paste_url,
        "paste_cid": source_cid,
        "tile_dir": str(tile_dir),
        "local_tile": tile_meta["local_tile"],
        "live_paste": tile_meta.get("live_paste"),
        "targets": targets_meta,
        "published": bool(args.publish),
    }
    record_path = ROOT / "publish" / f"paste-tile-{slug}.json"
    # Keep the root index in sync for static consumers as well.
    if cloudflare_dest is not None:
        refresh_cloudflare_tile_index()
    record_path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(record, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
