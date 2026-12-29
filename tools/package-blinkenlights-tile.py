#!/usr/bin/env python3
"""kant-tile/1 exec provider: package pipeline blinkenlights.

Renders each crate as a row of colored lights (one per stage) so progress is
visible at a glance on the harbourmaster NOC. Reads /tmp/package-pipeline-status.json.
"""
from __future__ import annotations

import html
import json
import os
import sys
import time
from pathlib import Path

STATUS_FILE = Path(os.environ.get("PACKAGE_PIPELINE_STATUS", "/mnt/data3/kant/package-pipeline-status.json"))
ROOT = Path(os.environ.get("FREEBUFF2_ROOT", "/home/mdupont/projects/freebuff2"))
CACHE_PATH = Path(os.environ.get("PACKAGE_BLINKEN_CACHE", "/tmp/package-blinkenlights-tile-cache.json"))

STAGES = ["git", "native", "nix", "wasm", "nora", "ipfs", "github"]
LIGHT = {"done": ("#5ce08a", "●"), "fail": ("#ff6b6b", "●"), "pending": ("#3a3f4b", "○")}


def esc(v):
    return html.escape(str(v if v is not None else ""))


def load_status():
    try:
        return json.loads(STATUS_FILE.read_text())
    except Exception:
        return {"crates": {}, "updated_at": 0}


def respond(status, body, content_type="text/html; charset=utf-8"):
    json.dump({"status": status, "content_type": content_type, "headers": {},
               "body": body}, sys.stdout)
    sys.stdout.write("\n")


def render(data):
    crates = sorted(data.get("crates", {}).keys())
    updated = data.get("updated_at", 0)
    updated_str = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(updated)) if updated else "—"
    total = len(crates) * len(STAGES)
    done = 0
    for c in crates:
        for s in STAGES:
            if data["crates"][c].get("stages", {}).get(s, {}).get("status") == "done":
                done += 1
    rows = ""
    for c in crates:
        st = data["crates"][c].get("stages", {})
        lights = ""
        for s in STAGES:
            info = st.get(s, {})
            status = info.get("status", "pending")
            color, glyph = LIGHT.get(status, ("#8a93a3", "○"))
            detail = esc(info.get("detail", ""))[:80]
            lights += f'<span style="color:{color};font-size:18px;margin:0 3px" title="{esc(s)}: {detail}">{glyph}</span>'
        rows += f"<tr><td style='font-size:12px'>{esc(c)}</td><td>{lights}</td></tr>"
    legend = "".join(
        f'<span style="color:{LIGHT["done"][0]};margin-right:10px">● done</span>'
        f'<span style="color:{LIGHT["fail"][0]};margin-right:10px">● fail</span>'
        f'<span style="color:{LIGHT["pending"][0]};margin-right:10px">○ pending</span>'
    )
    stage_header = "".join(f'<th style="font-size:10px;color:#8a93a3">{s}</th>' for s in STAGES)
    return f"""<!doctype html><html><head><meta charset="utf-8">
<title>Package blinkenlights</title>
<meta http-equiv="refresh" content="15">
<style>
body{{font-family:ui-monospace,monospace;background:#0b0d10;color:#d7dde5;padding:16px;margin:0}}
h1{{color:#f2c14e;font-size:14px;margin:0 0 4px}}
.dim{{color:#8a93a3;font-size:11px}}
table{{border-collapse:collapse;width:100%}}
td,th{{padding:4px 6px;font-size:12px;border-bottom:1px solid #1a1f2a}}
.blink{{animation:blink 1.2s infinite}}
@keyframes blink{{0%,100%{{opacity:1}}50%{{opacity:.3}}}}
</style>
<script>setTimeout(function(){{location.reload();}},15000);</script>
</head><body>
<h1>package blinkenlights <span style="color:#5ce08a">● live</span></h1>
<p class="dim">Progress: {done}/{total} stages done. Last updated: {esc(updated_str)}. Auto-refresh 15s.</p>
<p class="dim">{legend}</p>
<table><tr><th>crate</th><th>stages (git native nix wasm nora ipfs github)</th></tr>{rows}</table>
</body></html>"""


def main():
    try:
        request = json.load(sys.stdin)
    except Exception:
        request = {}
    data = load_status()
    respond(200, render(data))
    return 0


if __name__ == "__main__":
    sys.exit(main())