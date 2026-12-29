#!/usr/bin/env python3
"""kant-tile/1 exec provider: per-package pipeline status.

Surfaces git, native build, nix build, nora build, ipfs export, github publishing
and WASM for each crate in crates/zos-*. Reads /tmp/package-pipeline-status.json
written by tools/package-pipeline-worker.sh.
"""
from __future__ import annotations

import html
import json
import os
import subprocess
import sys
import time
from pathlib import Path

STATUS_FILE = Path(os.environ.get("PACKAGE_PIPELINE_STATUS", "/mnt/data3/kant/package-pipeline-status.json"))
ROOT = Path(os.environ.get("FREEBUFF2_ROOT", "/home/mdupont/projects/freebuff2"))
CRATES_DIR = ROOT / "crates"
CACHE_PATH = Path(os.environ.get("PACKAGE_PIPELINE_CACHE", "/tmp/package-pipeline-tile-cache.json"))

STAGES = ["git", "native", "nix", "wasm", "nora", "ipfs", "github"]


def esc(v):
    return html.escape(str(v if v is not None else ""))


def load_status():
    try:
        return json.loads(STATUS_FILE.read_text())
    except Exception:
        return {"crates": {}, "updated_at": 0}


def run_action(action, request):
    started = time.time()
    res = {"action": action, "started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(started))}
    try:
        if action == "worker":
            proc = subprocess.run(["bash", "tools/package-pipeline-worker.sh"], cwd=str(ROOT),
                                  capture_output=True, text=True, timeout=300)
            res.update({"ok": proc.returncode == 0, "returncode": proc.returncode,
                        "output": (proc.stdout + proc.stderr)[-2000:]})
        elif action == "refresh":
            res.update({"ok": True, "output": "refreshed"})
        else:
            res.update({"ok": False, "error": f"unknown action: {action}"})
    except subprocess.TimeoutExpired:
        res.update({"ok": False, "error": "command timed out"})
    except FileNotFoundError as exc:
        res.update({"ok": False, "error": str(exc)})
    except Exception as exc:
        res.update({"ok": False, "error": str(exc)})
    res["finished_at"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    res["duration_s"] = round(time.time() - started, 1)
    return res


def respond(status, body, content_type="text/html; charset=utf-8"):
    json.dump({"status": status, "content_type": content_type, "headers": {},
               "body": body}, sys.stdout)
    sys.stdout.write("\n")


def render(data, action_result=None):
    crates = sorted(data.get("crates", {}).keys())
    updated = data.get("updated_at", 0)
    updated_str = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(updated)) if updated else "—"
    rows = ""
    for c in crates:
        st = data["crates"][c].get("stages", {})
        cells = ""
        for s in STAGES:
            info = st.get(s, {})
            status = info.get("status", "pending")
            cls = "ok" if status == "done" else ("fail" if status == "fail" else "pend")
            detail = esc(info.get("detail", ""))[:60]
            cells += f"<td class='{cls}' title='{detail}'>{status}</td>"
        rows += f"<tr><td>{esc(c)}</td>{cells}</tr>"
    ar_html = ""
    if action_result:
        ok = action_result.get("ok")
        cls = "ok" if ok else "fail"
        out = esc(action_result.get("output") or action_result.get("error") or "")
        ar_html = (f"<div class='action-result {cls}'><p><strong>{esc(action_result.get('action'))}</strong>: "
                   f"{'ok' if ok else 'failed'} ({esc(action_result.get('duration_s'))}s)</p>"
                   f"<pre>{out}</pre></div>")
    legend = "".join(f"<th>{s}</th>" for s in STAGES)
    return f"""<!doctype html><html><head><meta charset="utf-8">
<title>Package pipeline</title>
<meta http-equiv="refresh" content="30">
<style>
body{{font-family:ui-monospace,monospace;background:#0b0d10;color:#d7dde5;padding:20px}}
h1,h2{{color:#f2c14e}} table{{border-collapse:collapse;width:100%;margin:8px 0}}
td,th{{border:1px solid #2a2f3a;padding:4px 8px;font-size:12px}}
.dim{{color:#8a93a3}} code{{color:#ff8a5c}}
.ok{{color:#5ce08a}} .fail{{color:#ff6b6b}} .pend{{color:#8a93a3}}
.btn{{display:inline-block;margin:4px 6px 4px 0;padding:6px 12px;background:#1a2332;border:1px solid #2a2f3a;border-radius:6px;color:#d7dde5;text-decoration:none;font-size:12px;cursor:pointer}}
.action-result{{margin:12px 0;padding:10px;border:1px solid #2a2f3a;border-radius:6px;background:#11161f}}
.action-result.ok{{border-color:#5ce08a}} .action-result.fail{{border-color:#ff6b6b}}
.action-result pre{{max-height:220px;overflow:auto;background:#0a0e14;padding:8px;border-radius:4px;font-size:11px;white-space:pre-wrap}}
</style>
<script>setTimeout(function(){{location.reload();}},30000);</script>
</head><body>
<h1>Package pipeline <span style="color:#5ce08a">● live</span></h1>
<p class="dim">Per-crate stages. Last updated: {esc(updated_str)}. Auto-refresh 30s.</p>
{ar_html}
<div>
  <a class="btn" href="/tile/package-pipeline">Refresh</a>
  <a class="btn" href="/tile/package-pipeline?action=worker">Run worker (one crate)</a>
</div>
<table><tr><th>crate</th>{legend}</tr>{rows}</table>
<p class="dim">Status file: <code>{esc(STATUS_FILE)}</code>. Worker: <code>tools/package-pipeline-worker.sh</code>.</p>
</body></html>"""


def main():
    try:
        request = json.load(sys.stdin)
    except Exception:
        request = {}
    query = request.get("query") or {}
    action = str(query.get("action", "")).strip().lower()
    action_result = None
    if action:
        request["query"] = query
        action_result = run_action(action, request)
    data = load_status()
    respond(200, render(data, action_result))
    return 0


if __name__ == "__main__":
    sys.exit(main())