#!/usr/bin/env python3
"""Build the public deployment report from the staged artifact registry.

Reads cloudflare/assets/artifacts.json and manifest.json (produced by
tools/build-artifact-registry.py) and writes report.html next to them so the
same `wrangler deploy` publishes it at /report. The report includes a
client-side live check panel; it runs automatically when served over HTTP(S).
"""

from __future__ import annotations

import argparse
import html
import json
import os
import sys
import time
from pathlib import Path

DEFAULT_PUBLIC_BASE = "https://freebuff2-ipfs-public.purple-fire-b881.workers.dev"


def esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--assets", default=None, help="staged cloudflare/assets directory")
    ap.add_argument("--public-base", default=None, help="public Worker base URL")
    args = ap.parse_args()

    root = Path(__file__).resolve().parent.parent
    assets = Path(args.assets).resolve() if args.assets else root / "cloudflare" / "assets"
    registry_path = assets / "artifacts.json"
    manifest_path = assets / "manifest.json"
    for path in (registry_path, manifest_path):
        if not path.is_file():
            print(
                f"deployment-report: missing {path}; run tools/build-artifact-registry.py first",
                file=sys.stderr,
            )
            return 1

    registry = json.loads(registry_path.read_text(encoding="utf-8"))
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if isinstance(manifest, dict) and isinstance(manifest.get("cids"), list):
        manifest_count = len(manifest["cids"])
    else:
        manifest_count = len(manifest)
    base = (
        args.public_base
        or os.environ.get("PUBLIC_BASE")
        or registry.get("public_base")
        or DEFAULT_PUBLIC_BASE
    ).rstrip("/")

    git = registry["git"]
    repo_url = git["repo_url"].rstrip("/")
    commit = git["commit"]
    commit_url = git.get("commit_url") or f"{repo_url}/commit/{commit}"
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com").rstrip("/")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if not repo and repo_url.startswith("https://github.com/"):
        repo = repo_url[len("https://github.com/") :]
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    run_url = f"{server}/{repo}/actions/runs/{run_id}" if repo and run_id else ""
    ref_name = os.environ.get("GITHUB_REF_NAME", "")
    worker_name = os.environ.get("CLOUDFLARE_WORKER_NAME", "")
    version = registry.get("version", "0.0.0")
    generated_at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    artifacts = registry.get("artifacts", [])
    nix_files = registry.get("nix", {}).get("files", [])
    nix_flake = registry.get("nix", {}).get("flake")
    all_nix_files = list(nix_files)
    if nix_flake and not any(n["name"] == nix_flake["name"] for n in all_nix_files):
        all_nix_files.append(nix_flake)
    aggregator_chat = registry.get("chat", {}).get("aggregator", {})

    report_data = {
        "public_base": base,
        "artifact_count": len(artifacts),
        "manifest_count": manifest_count,
        "artifacts": [
            {"id": a["id"], "cid": a["cid"], "bytes": a["bytes"], "sha256": a["sha256"]}
            for a in artifacts
        ],
        "nix_files": [{"name": n["name"], "path": n["path"]} for n in all_nix_files],
    }
    data_json = json.dumps(report_data, separators=(",", ":")).replace("</", "<\\/")

    parts: list[str] = [
        "<!doctype html>",
        '<html lang="en">',
        "<head>",
        '<meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        f"<title>freebuff2 {esc(version)} deployment report</title>",
        "<style>",
        "  :root { color-scheme: dark; }",
        '  body { font: 15px/1.55 system-ui, -apple-system, "Segoe UI", sans-serif; max-width: 1100px; margin: 2rem auto; padding: 0 1rem 3rem; background: #0b0f0c; color: #d6ead6; }',
        "  h1 { font-size: 1.65rem; margin: 0 0 .25rem; }",
        "  h2 { font-size: 1.15rem; margin: 0 0 .6rem; }",
        "  h3 { font-size: 1rem; margin: 0 0 .35rem; }",
        "  a { color: #7fdcff; }",
        "  code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; color: #c8ffd0; word-break: break-all; }",
        "  pre { background: #060906; border: 1px solid #1c3525; border-radius: 6px; padding: 10px; overflow: auto; white-space: pre-wrap; }",
        "  .muted { color: #8aa08a; font-size: 13px; }",
        "  .card { border: 1px solid #22382a; background: #111812; padding: 14px 16px; border-radius: 10px; margin: 1rem 0; }",
        "  .summary { display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 10px; margin: 1rem 0; }",
        "  .stat { border: 1px solid #22382a; background: #0d130e; border-radius: 10px; padding: 10px 12px; }",
        "  .stat strong { display: block; font-size: 1.35rem; color: #7fdcff; }",
        "  .meta { display: grid; grid-template-columns: max-content 1fr; gap: 3px 12px; font-size: 13px; }",
        "  .meta div:nth-child(odd) { color: #8aa08a; }",
        "  .links { display: flex; flex-wrap: wrap; gap: 8px 14px; margin: 8px 0; }",
        "  .artifact { border: 1px solid #22382a; background: #0d130e; border-radius: 10px; padding: 12px 14px; margin: 10px 0; }",
        "  .status { display: inline-block; border-radius: 999px; padding: 2px 9px; font-size: 12px; font-weight: 600; }",
        "  .status.idle { background: #243024; color: #b9cbb9; }",
        "  .status.pass { background: #143d20; color: #9cf7ad; }",
        "  .status.fail { background: #4a1b1b; color: #ffb3b3; }",
        "  .checks { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 4px 14px; margin: 8px 0; font-size: 13px; }",
        "  .check-ok { color: #9cf7ad; }",
        "  .check-fail { color: #ffb3b3; }",
        "  table { width: 100%; border-collapse: collapse; font-size: 13px; }",
        "  th, td { border-bottom: 1px solid #1c3525; padding: 6px 8px; text-align: left; vertical-align: top; }",
        "  th { color: #8aa08a; font-weight: 600; }",
        "  button { background: #143d20; color: #c8ffd0; border: 1px solid #2f6b3f; border-radius: 7px; padding: 6px 12px; font: inherit; cursor: pointer; }",
        "  button:disabled { opacity: .55; cursor: not-allowed; }",
        "</style>",
        "</head>",
        "<body>",
        "<h1>freebuff2 deployment report</h1>",
        f'<p class="muted">Generated {esc(generated_at)} · version {esc(version)} · commit <a href="{esc(commit_url)}"><code>{esc(commit[:12])}</code></a> · <a href="{esc(base)}/artifacts.json">artifacts.json</a> · <a href="{esc(base)}/aggregator">aggregator</a></p>',
        '<section class="card">',
        "<h2>Build and public deployment</h2>",
        '<div class="meta">',
        "<div>Public base</div>",
        f'<div><a href="{esc(base)}/report"><code>{esc(base)}/report</code></a></div>',
        "<div>Worker name</div>",
        f'<div><code>{esc(worker_name or "(from wrangler.toml)")}</code></div>',
        "<div>Source repository</div>",
        f'<div><a href="{esc(repo_url)}">{esc(repo_url)}</a></div>',
        "<div>Commit</div>",
        f'<div><a href="{esc(commit_url)}"><code>{esc(commit)}</code></a></div>',
    ]
    if run_url:
        parts.append("<div>GitHub Actions run</div>")
        parts.append(f'<div><a href="{esc(run_url)}">{esc(run_url)}</a></div>')
    if ref_name:
        parts.append("<div>Triggered ref</div>")
        parts.append(f"<div><code>{esc(ref_name)}</code></div>")
    parts += [
        "<div>Registry sources</div>",
        "<div>cloudflare/assets/artifacts.json, manifest.json, nix/, report.html</div>",
        "<div>GitHub artifact</div>",
        "<div><code>freebuff2-deployment-report</code> (report.html)</div>",
        "</div>",
        '<p class="muted">The report is generated during staging from the same registry and manifest that are deployed to the Cloudflare Worker, then uploaded as a GitHub Actions artifact. Fork the repository, add <code>CLOUDFLARE_API_TOKEN</code> and <code>CLOUDFLARE_ACCOUNT_ID</code> as repository secrets, and push to <code>main</code> to publish your own copy.</p>',
        "</section>",
        '<div class="summary">',
        f'<div class="stat"><strong>{len(artifacts)}</strong><span class="muted">artifacts</span></div>',
        f'<div class="stat"><strong>{manifest_count}</strong><span class="muted">manifest CIDs</span></div>',
        f'<div class="stat"><strong>{len(all_nix_files)}</strong><span class="muted">Nix files</span></div>',
        f'<div class="stat"><strong>{len(artifacts) + (1 if aggregator_chat else 0)}</strong><span class="muted">chat rooms</span></div>',
        "</div>",
        '<section class="card">',
        "<h2>Live checks <span id=\"live-status\" class=\"status idle\">NOT RUN</span></h2>",
        '<p class="muted" id="live-note">Checks run against the public Worker on page load when served over HTTP(S).</p>',
        '<div class="links"><button type="button" id="run-checks">Re-run live checks</button></div>',
        '<div class="checks" id="live-checks"></div>',
        f'<script id="report-data" type="application/json">{data_json}</script>',
        "<script>",
        "(function () {",
        "  const data = JSON.parse(document.getElementById('report-data').textContent);",
        "  const base = data.public_base.replace(/\\/$/, '');",
        "  const statusEl = document.getElementById('live-status');",
        "  const checksEl = document.getElementById('live-checks');",
        "  const button = document.getElementById('run-checks');",
        "  const note = document.getElementById('live-note');",
        "  async function check(label, fn) {",
        "    try {",
        "      const detail = await fn();",
        "      return { label, ok: true, detail: detail || '' };",
        "    } catch (error) {",
        "      return { label, ok: false, detail: String(error && error.message || error) };",
        "    }",
        "  }",
        "  async function run() {",
        "    button.disabled = true;",
        "    statusEl.className = 'status idle';",
        "    statusEl.textContent = 'CHECKING…';",
        "    checksEl.textContent = '';",
        "    const results = [];",
        "    results.push(await check('gateway root manifest', async () => {",
        "      const r = await fetch(base + '/', { cache: 'no-store' });",
        "      if (!r.ok) throw new Error('HTTP ' + r.status);",
        "      const j = await r.json();",
        "      if (!(j.count >= data.manifest_count)) throw new Error('count ' + j.count + ' < ' + data.manifest_count);",
        "      return j.count + ' CIDs';",
        "    }));",
        "    results.push(await check('artifact registry /artifacts.json', async () => {",
        "      const r = await fetch(base + '/artifacts.json', { cache: 'no-store' });",
        "      if (!r.ok) throw new Error('HTTP ' + r.status);",
        "      const j = await r.json();",
        "      if (!(Array.isArray(j.artifacts) && j.artifacts.length >= data.artifact_count)) throw new Error('artifact count mismatch');",
        "      return j.artifacts.length + ' artifacts';",
        "    }));",
        "    results.push(await check('aggregator page /aggregator', async () => {",
        "      const r = await fetch(base + '/aggregator', { cache: 'no-store' });",
        "      if (!r.ok) throw new Error('HTTP ' + r.status);",
        "      return 'HTTP 200';",
        "    }));",
        "    results.push(await check('report page /report', async () => {",
        "      const r = await fetch(base + '/report', { cache: 'no-store' });",
        "      if (!r.ok) throw new Error('HTTP ' + r.status);",
        "      return 'HTTP 200';",
        "    }));",
        "    results.push(await check('relay /relay/health', async () => {",
        "      const r = await fetch(base + '/relay/health', { cache: 'no-store' });",
        "      if (!r.ok) throw new Error('HTTP ' + r.status);",
        "      const j = await r.json();",
        "      if (!j.ok) throw new Error('ok != true');",
        "      if (typeof j.commit !== 'string' || !j.commit) throw new Error('commit is not a string');",
        "      return 'commit=' + j.commit.slice(0, 12) + ' durable=' + j.durable + ' mode=' + j.mode;",
        "    }));",
        "    for (const art of data.artifacts) {",
        "      results.push(await check('artifact ' + art.id, async () => {",
        "        const r = await fetch(base + '/ipfs/' + art.cid, { method: 'HEAD', cache: 'no-store' });",
        "        if (!r.ok) throw new Error('HTTP ' + r.status);",
        "        let len = r.headers.get('x-ipfs-bytes') || r.headers.get('content-length');",
        "        if (len === null) {",
        "          const g = await fetch(base + '/ipfs/' + art.cid, { cache: 'no-store' });",
        "          if (!g.ok) throw new Error('GET HTTP ' + g.status);",
        "          len = String((await g.arrayBuffer()).byteLength);",
        "        }",
        "        const sha = r.headers.get('x-ipfs-sha256');",
        "        if (len !== String(art.bytes)) throw new Error('bytes ' + len + ' != ' + art.bytes);",
        "        if (sha !== art.sha256) throw new Error('sha256 mismatch');",
        "        return art.bytes + ' bytes · sha256 ok';",
        "      }));",
        "    }",
        "    for (const nf of data.nix_files) {",
        "      results.push(await check('nix ' + nf.name, async () => {",
        "        const r = await fetch(base + nf.path, { cache: 'no-store' });",
        "        if (!r.ok) throw new Error('HTTP ' + r.status);",
        "        const text = await r.text();",
        "        if (!text.trim()) throw new Error('empty file');",
        "        return text.length + ' bytes';",
        "      }));",
        "    }",
        "    const failed = results.filter((r) => !r.ok).length;",
        "    statusEl.className = 'status ' + (failed ? 'fail' : 'pass');",
        "    statusEl.textContent = failed ? 'LIVE · ' + failed + ' CHECK(S) FAILED' : 'LIVE · ALL CHECKS PASS';",
        "    for (const result of results) {",
        "      const row = document.createElement('div');",
        "      row.className = result.ok ? 'check-ok' : 'check-fail';",
        "      row.textContent = (result.ok ? 'PASS ' : 'FAIL ') + result.label + (result.detail ? ' — ' + result.detail : '');",
        "      checksEl.appendChild(row);",
        "    }",
        "    note.textContent = results.length + ' live checks against ' + base + '.';",
        "    button.disabled = false;",
        "  }",
        "  button.addEventListener('click', run);",
        "  if (location.protocol === 'http:' || location.protocol === 'https:') {",
        "    run();",
        "  } else {",
        "    note.textContent = 'This is a saved copy. Open ' + base + '/report on the deployed Worker for live checks.';",
        "  }",
        "})();",
        "</script>",
        "</section>",
        '<section class="card">',
        "<h2>Public routes</h2>",
        '<div class="links">',
        f'<a href="{esc(base)}/report">/report</a>',
        f'<a href="{esc(base)}/aggregator">/aggregator</a>',
        f'<a href="{esc(base)}/artifacts.json">/artifacts.json</a>',
        f'<a href="{esc(base)}/">/ (manifest JSON)</a>',
        f'<a href="{esc(base)}/chat">/chat</a>',
        f'<a href="{esc(base)}/relay/health">/relay/health</a>',
        f'<a href="{esc(base)}/ipfs/"><code>/ipfs/&lt;cid&gt;</code></a>',
        "</div>",
        "</section>",
        '<section class="card">',
        "<h2>Binaries and files</h2>",
        '<p class="muted">Each artifact is addressable by its raw CIDv1, has a standalone Nix derivation pinned to the same bytes, and a deterministic chat room. GitHub source links are pinned to the built commit.</p>',
    ]
    for art in artifacts:
        links = [
            f'<a href="{esc(art["ipfs"]["url"])}">IPFS download</a>',
            f'<a href="{esc(art["nix"]["url"])}">Nix file</a>',
            f'<a href="{esc(art["nix"]["ipfs_url"])}">Nix file (IPFS)</a>',
            f'<a href="{esc(art["chat"]["url"])}">Chat room</a>',
        ]
        git_files = art.get("git", {}).get("files", [])
        for gf in git_files:
            links.append(f'<a href="{esc(gf["blob_url"])}">git:{esc(gf["path"])}</a>')
        if not git_files:
            links.append(f'<a href="{esc(art["git"]["commit_url"])}">Git commit</a>')
        parts += [
            '<article class="artifact">',
            f'<h3>{esc(art["id"])} <span class="muted">· {esc(art["kind"])} · {art["bytes"]} bytes</span></h3>',
            f'<p>{esc(art["description"])}</p>',
            '<div class="links">' + "".join(links) + "</div>",
            '<div class="meta">',
            "<div>IPFS CID</div>",
            f'<div><code>{esc(art["cid"])}</code></div>',
            "<div>SHA-256</div>",
            f'<div><code>{esc(art["sha256"])}</code></div>',
            "<div>Nix hash</div>",
            f'<div><code>{esc(art["nix"]["hash"])}</code></div>',
            "<div>Chat room</div>",
            f'<div><code>{esc(art["chat"]["room"])}</code> · <a href="{esc(art["chat"]["url"])}">open</a></div>',
            "</div>",
            "</article>",
        ]
    parts += [
        "</section>",
        '<section class="card">',
        "<h2>Nix files</h2>",
        f'<p class="muted">Flake: <a href="{esc(nix_flake["url"])}">flake.nix</a> · <a href="{esc(nix_flake["ipfs_url"])}">IPFS</a> · hash <code>{esc(nix_flake["hash"])}</code></p>' if nix_flake else '<p class="muted">No flake recorded.</p>',
        "<table>",
        "<thead><tr><th>File</th><th>IPFS CID</th><th>Nix SRI hash</th></tr></thead>",
        "<tbody>",
    ]
    for nf in all_nix_files:
        parts.append(
            "<tr>"
            f'<td><a href="{esc(nf["url"])}">{esc(nf["name"])}</a></td>'
            f'<td><a href="{esc(nf["ipfs_url"])}"><code>{esc(nf["ipfs_cid"])}</code></a></td>'
            f'<td><code>{esc(nf["hash"])}</code></td>'
            "</tr>"
        )
    parts += [
        "</tbody>",
        "</table>",
        "</section>",
        '<section class="card">',
        "<h2>Chat rooms</h2>",
        "<p class=\"muted\">Room secrets are not published here; open a room by ID or enter your own secret in the chat client.</p>",
        "<table>",
        "<thead><tr><th>Room</th><th>Room ID</th></tr></thead>",
        "<tbody>",
    ]
    if aggregator_chat:
        parts.append(
            "<tr>"
            f'<td><a href="{esc(aggregator_chat["url"])}">central aggregator</a></td>'
            f'<td><code>{esc(aggregator_chat["room"])}</code></td>'
            "</tr>"
        )
    for art in artifacts:
        chat = art["chat"]
        parts.append(
            "<tr>"
            f'<td><a href="{esc(chat["url"])}">{esc(art["id"])}</a></td>'
            f'<td><code>{esc(chat["room"])}</code></td>'
            "</tr>"
        )
    parts += [
        "</tbody>",
        "</table>",
        "</section>",
        '<section class="card">',
        "<h2>How this report is published</h2>",
        "<pre>.github/workflows/cloudflare.yml\n"
        "  → build Rust/WASM core, native binary, zos plugin, tests\n"
        "  → tools/stage-cloudflare.sh\n"
        "      → tools/build-artifact-registry.py\n"
        "      → tools/build-deployment-report.py  (report.html)\n"
        "  → actions/upload-artifact: freebuff2-ipfs-public-rust-wasm\n"
        "  → actions/upload-artifact: freebuff2-deployment-report\n"
        "  → wrangler deploy (CLOUDFLARE_API_TOKEN + CLOUDFLARE_ACCOUNT_ID secrets)\n"
        "  → tools/seed-artifact-rooms.sh</pre>",
        '<p class="muted">For your own deployment, fork or clone the repository, add the two Cloudflare secrets under Settings → Secrets and variables → Actions, optionally set the <code>CLOUDFLARE_WORKER_NAME</code> and <code>ARTIFACT_GATEWAY_URL</code> repository variables, then push to <code>main</code> or run the workflow manually. The same report will be published at <code>&lt;your-worker-url&gt;/report</code> and attached to the workflow run as <code>freebuff2-deployment-report</code>.</p>',
        "</section>",
        f'<p class="muted">Report generated by <code>tools/build-deployment-report.py</code> from the staged registry and manifest.</p>',
        "</body>",
        "</html>",
        "",
    ]

    out_path = assets / "report.html"
    out_path.write_text("\n".join(parts), encoding="utf-8")
    print(
        json.dumps(
            {
                "report": str(out_path),
                "public_url": f"{base}/report",
                "artifacts": len(artifacts),
                "manifest_cids": manifest_count,
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
