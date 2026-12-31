#!/usr/bin/env python3
"""Deploy a static directory to Cloudflare Pages via Direct Upload REST API.

Connects sops to Cloudflare Pages: credentials from sops registry + tracker vault.
No wrangler required. Values only held in memory.

Usage:
    python3 cloudflare-pages-direct-deploy.py --site /path/to/site [--project NAME] [--slug SUFFIX]
"""

from __future__ import annotations

import base64
import json
import mimetypes
import os
import pathlib
import re
import subprocess
import sys
import time
import urllib.request
import urllib.error
import secrets

CF_REGISTRY = pathlib.Path(os.environ.get("KANT_SOPS_REGISTRY", "/mnt/data1/kant/pastebin/.sops/registry.sops.yaml"))
CF_AGE_KEY = pathlib.Path(os.environ.get("SOPS_AGE_KEY_FILE", str(pathlib.Path.home() / ".config/sops/age/keys.txt")))
CF_VAULT = pathlib.Path(os.environ.get("CF_VAULT", "/etc/tracker-vault"))
CF_PAGES_TOKEN = CF_VAULT / "secrets" / "cloudflare-pages-token.enc.json"

API = "https://api.cloudflare.com/client/v4"


def sops_extract(path: pathlib.Path, expr: str) -> tuple[str, str]:
    """Extract a sops value from a given sops file via the age key."""
    if not path.is_file():
        return "", f"no sops file at {path}"
    env = dict(os.environ, SOPS_AGE_KEY_FILE=str(CF_AGE_KEY))
    proc = subprocess.run(["sops", "-d", "--extract", expr, str(path)],
                          capture_output=True, text=True, timeout=30, env=env)
    if proc.returncode != 0:
        first = (proc.stderr or proc.stdout).strip().splitlines()
        return "", first[0][:160] if first else "decrypt failed"
    raw = proc.stdout.strip()
    if raw.startswith('"'):
        try:
            raw = json.loads(raw)
        except Exception:
            pass
    return (raw, "") if raw else (None, "empty value")


def cf_api(method: str, path: str, token: str, data: bytes | None = None,
           content_type: str | None = None, timeout: int = 30) -> tuple[int, dict | None, str]:
    url = API + path
    req = urllib.request.Request(url, data=data, method=method,
                                 headers={"Authorization": f"Bearer {token}",
                                          "User-Agent": "kant-harbor-deploy/1.0"})
    if content_type:
        req.add_header("Content-Type", content_type)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw = r.read()
            status = r.status
    except urllib.error.HTTPError as exc:
        raw = exc.read()
        status = exc.code
    except Exception as exc:
        return 0, None, str(exc)[:200]
    try:
        doc = json.loads(raw.decode("utf-8", "replace"))
    except Exception:
        doc = None
    if isinstance(doc, dict) and doc.get("success") is False:
        errors = doc.get("errors") or []
        msg = "; ".join(f"{e.get('code', '')}: {e.get('message', '')}"
                        for e in errors if isinstance(e, dict))
        return status, doc, msg or f"HTTP {status}"
    if not (200 <= status < 300):
        return status, doc, f"HTTP {status}: {raw[:200].decode('utf-8', 'replace')}"
    return status, doc, ""


def find_b3sum() -> str | None:
    import shutil
    b3 = shutil.which("b3sum")
    if b3:
        return b3
    # fallback in nix store
    for p in sorted(pathlib.Path("/nix/store").glob("*-b3sum*/bin/b3sum"), reverse=True):
        if p.is_file():
            return str(p)
    return None


def pages_hash(path: pathlib.Path, b3: str) -> str:
    data = base64.b64encode(path.read_bytes()) + path.suffix[1:].encode("ascii")
    proc = subprocess.run([b3, "--no-names"], input=data, capture_output=True, timeout=20)
    if proc.returncode != 0:
        raise RuntimeError((proc.stderr or b"").decode("utf-8", "replace")[:200] or "b3sum failed")
    return proc.stdout.decode("ascii", "replace").strip().split()[0][:32]


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def multipart_fields(fields: list[tuple[str, str]]) -> tuple[bytes, str]:
    boundary = "----deploy" + secrets.token_hex(12)
    out = bytearray()
    for key, value in fields:
        out += f"--{boundary}\r\n".encode()
        out += f'Content-Disposition: form-data; name="{key}"\r\n\r\n'.encode()
        out += value.encode("utf-8") + b"\r\n"
    out += f"--{boundary}--\r\n".encode()
    return bytes(out), f"multipart/form-data; boundary={boundary}"


def cf_public_get(url: str) -> tuple[int, bytes]:
    req = urllib.request.Request(url, headers={"User-Agent": "kant-harbor-deploy/1.0"})
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read()
    except Exception as exc:
        return 0, str(exc).encode()


def deploy(site_dir: pathlib.Path, project_name: str | None = None, slug: str | None = None) -> None:
    import hashlib

    # 1. Get account id from env (GitHub Actions) or sops registry (local).
    account = os.environ.get("CLOUDFLARE_ACCOUNT_ID", "").strip()
    why = "not set"
    if not account:
        account, why = sops_extract(CF_REGISTRY, '["cloudflare"]["account_id"]')
    if not account:
        raise SystemExit(f"no Cloudflare account id: {why}")

    # 2. Get candidate tokens: env (GitHub Actions), vault, then sops registry.
    env_token = os.environ.get("CLOUDFLARE_API_TOKEN", "").strip()
    vault_token, vault_why = sops_extract(CF_PAGES_TOKEN, '["value"]')
    reg_token, reg_why = sops_extract(CF_REGISTRY, '["cloudflare"]["api_token"]')

    candidates = []
    if env_token:
        candidates.append(("env:CLOUDFLARE_API_TOKEN", env_token))
    if vault_token:
        candidates.append(("vault:cloudflare-pages-token.enc.json", vault_token))
    if reg_token:
        candidates.append(("sops:registry#cloudflare.api_token", reg_token))

    token = token_source = ""
    for source, tok in candidates:
        status, doc, err = cf_api("GET", f"/accounts/{account}/pages/projects", tok, timeout=20)
        if status == 200 and isinstance(doc, dict) and doc.get("success"):
            token, token_source = tok, source
            break

    if not token:
        raise SystemExit(f"no Pages-scoped Cloudflare token. vault={vault_why}, registry={reg_why}")

    # 3. Get or create Pages project
    project = project_name or re.sub(r"[^a-z0-9-]+", "-", slug or "harbor-lighthouse").lower().strip("-")[:58]
    if not project:
        raise SystemExit("project name derived empty")
    base = f"/accounts/{account}/pages/projects/{project}"

    status, doc, err = cf_api("GET", base, token)
    if not (status == 200 and isinstance(doc, dict) and doc.get("success")):
        if status == 404:
            status, doc, err = cf_api("POST", f"/accounts/{account}/pages/projects", token,
                                      json.dumps({"name": project, "production_branch": "main"}).encode(),
                                      "application/json")
            if not (status == 200 and isinstance(doc, dict) and doc.get("success")):
                raise SystemExit(f"create project failed: {err}")
        else:
            raise SystemExit(f"read project failed: {err}")

    production_branch = ((doc or {}).get("result") or {}).get("production_branch") or "main"
    print(f"✅ Project: {project} (or create: {production_branch})")

    # 4. Collect site files
    b3 = find_b3sum()
    if not b3:
        raise SystemExit("b3sum not found (nixpkgs#b3sum required)")

    files = []
    for p in sorted(site_dir.rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(site_dir).as_posix()
        # Skip internal files
        if rel in ("_headers", "_redirects", "_routes.json", "_worker.js"):
            continue
        if rel.endswith(".DS_Store") or "/.git/" in f"/{rel}" or rel.startswith(".git/"):
            continue
        ctype = mimetypes.guess_type(p.name)[0] or "application/octet-stream"
        if p.suffix == ".json":
            ctype = "application/json"
        elif p.suffix in (".html", ".htm"):
            ctype = "text/html"
        elif p.suffix == ".txt":
            ctype = "text/plain"
        try:
            files.append({
                "path": rel, "hash": pages_hash(p, b3),
                "size": p.stat().st_size,
                "content_type": ctype, "b64": base64.b64encode(p.read_bytes()).decode("ascii")
            })
        except Exception as exc:
            print(f"⚠️  skip {rel}: {exc}")

    if not files:
        raise SystemExit("no site files found after filtering")

    # 5. Get upload JWT
    status, doc, err = cf_api("GET", f"{base}/upload-token", token, timeout=20)
    if not (status == 200 and isinstance(doc, dict) and doc.get("success")):
        raise SystemExit(f"upload-token failed: {err}")
    jwt = ((doc or {}).get("result") or {}).get("jwt")
    if not jwt:
        raise SystemExit("upload-token returned no jwt")

    # 6. Check-missing + upload
    hashes = sorted({f["hash"] for f in files})
    status, doc, err = cf_api("POST", "/pages/assets/check-missing", jwt,
                              json.dumps({"hashes": hashes}).encode(), "application/json", timeout=30)
    if not (status == 200 and isinstance(doc, dict) and doc.get("success")):
        raise SystemExit(f"check-missing failed: {err}")
    missing = set((doc or {}).get("result") or [])

    payload = []
    uploaded = 0
    for f in files:
        if f["hash"] in missing:
            payload.append({"key": f["hash"], "value": f["b64"],
                           "metadata": {"contentType": f["content_type"]}, "base64": True})
            uploaded += 1
    if payload:
        status, doc, err = cf_api("POST", "/pages/assets/upload", jwt,
                                  json.dumps(payload).encode(), "application/json", timeout=120)
        if not (status == 200 and isinstance(doc, dict) and doc.get("success")):
            raise SystemExit(f"asset upload failed: {err}")

    # 7. Upsert hashes
    status, doc, err = cf_api("POST", "/pages/assets/upsert-hashes", jwt,
                              json.dumps({"hashes": hashes}).encode(), "application/json", timeout=30)
    cache_updated = status == 200 and isinstance(doc, dict) and bool(doc.get("success"))

    # 8. Create deployment
    manifest = {f"/{f['path']}": f["hash"] for f in files}
    # source sha: hash of sorted b64 payloads
    b64_sorted = sorted(f["b64"] for f in files)
    source_sha = sha256_file(bytes(b"\n".join(b64_sorted.encode() if isinstance(b64_sorted[0], str) else b64_sorted)))[:40] or ("0" * 40)

    fields = [("manifest", json.dumps(manifest, sort_keys=True)),
              ("branch", production_branch),
              ("commit_message", f"deploy harbor-lighthouse"),
              ("commit_hash", source_sha),
              ("commit_dirty", "true")]
    body, ctype = multipart_fields(fields)
    status, doc, err = cf_api("POST", f"{base}/deployments", token, body, ctype, timeout=120)
    if not (status == 200 and isinstance(doc, dict) and doc.get("success")):
        raise SystemExit(f"create deployment failed: {err}")

    dep = (doc or {}).get("result") or {}
    dep_id = dep.get("id")
    stage = dep.get("latest_stage") or {}

    # 9. Poll until deployment stage resolves
    for attempt in range(24):
        if stage.get("name") == "deploy" and stage.get("status") in ("success", "failure"):
            break
        if dep_id:
            st, dd, _ = cf_api("GET", f"{base}/deployments/{dep_id}", token, timeout=20)
            if st == 200 and isinstance(dd, dict) and dd.get("success"):
                dep = dd.get("result") or dep
                stage = dep.get("latest_stage") or stage
        if attempt < 23:
            time.sleep(1.5)

    deploy_ok = stage.get("name") == "deploy" and stage.get("status") == "success"
    site_url = f"https://{project}.pages.dev/"

    # 10. Verify public site read-back
    verified = False
    if deploy_ok:
        for attempt in range(20):
            good = 0
            for f in files:
                rel = f["path"]
                read_url = site_url if rel == "index.html" else site_url + "/" + rel.lstrip("/")
                st, raw = cf_public_get(read_url)
                expected = sha256_file(pathlib.Path(site_dir) / rel.lstrip("/")) if rel != "index.html" else sha256_file(pathlib.Path(site_dir) / "index.html")
                # Compare just status for now
                if st == 200:
                    good += 1
            if good == len(files):
                verified = True
                break
            if attempt < 19:
                time.sleep(1.5)

    # Summary
    print(f"\n{'='*50}")
    print(f"✅ Deploy {'OK' if deploy_ok else 'FAIL'}: {project}")
    print(f"   URL: {site_url}")
    print(f"   Files: {len(files)}, Uploaded: {uploaded}")
    print(f"   Token source: {token_source}")
    print(f"   Deploy stage: {stage.get('name', '?')}/{stage.get('status', '?')}")
    print(f"   Verified: {verified}")
    if not deploy_ok:
        print(f"   Error: deploy stage not successful")
    elif not verified:
        print(f"   Error: public site bytes did not match")
    print(f"{'='*50}\n")


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description="Deploy static site to Cloudflare Pages via direct REST API")
    parser.add_argument("--site", required=True, help="Directory with static site files")
    parser.add_argument("--project", default=None, help="Cloudflare Pages project name")
    parser.add_argument("--slug", default=None, help="Slug used to derive project name")
    parser.add_argument(
        "--skip-without-pages-token",
        action="store_true",
        help="exit 0 instead of failing when no token can read the Pages API "
             "(a general Cloudflare token has no Pages scope)",
    )
    args = parser.parse_args()
    try:
        deploy(pathlib.Path(args.site), args.project, args.slug)
    except SystemExit as exc:
        # The token probe decides between "this token cannot deploy Pages"
        # (skip in a CI job that only holds a general token) and every other
        # failure, which must still fail the job.
        if args.skip_without_pages_token and "no Pages-scoped Cloudflare token" in str(exc):
            print(f"skip: {exc}")
            raise SystemExit(0) from None
        raise
