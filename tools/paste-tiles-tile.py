#!/usr/bin/env python3
"""kant-tile/1 exec tile listing paste tiles published from Kant pastes."""

from __future__ import annotations

import datetime as dt
import html
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TILES_ROOT = ROOT / "publish" / "paste-tiles"


def esc(value: object) -> str:
    return html.escape(str(value if value is not None else ""), quote=True)


def respond(status: int, body: str, content_type: str = "text/html; charset=utf-8") -> None:
    json.dump(
        {"status": status, "content_type": content_type, "headers": {}, "body": body},
        sys.stdout,
    )
    sys.stdout.write("\n")


def render() -> str:
    records = []
    if TILES_ROOT.is_dir():
        for tile_dir in sorted(p for p in TILES_ROOT.iterdir() if p.is_dir()):
            meta_path = tile_dir / "tile.json"
            if not meta_path.is_file():
                continue
            try:
                meta = json.loads(meta_path.read_text(encoding="utf-8"))
            except Exception:
                meta = {"name": tile_dir.name}
            records.append((tile_dir.name, meta))
    now = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    rows = []
    for slug, meta in records:
        targets = meta.get("targets") or {}
        cf = (targets.get("cloudflare") or {}).get("url") or ""
        gh = (targets.get("github") or {}).get("url") or ""
        dh = targets.get("dockerhub") or {}
        paste = meta.get("source_paste") or ""
        links = [f'<a href="/tile/{esc(slug)}">live tile</a>']
        if paste:
            links.append(
                f'<a href="https://solana.solfunmeme.com/pastebin/paste/{esc(paste)}">paste</a>'
            )
        if cf:
            links.append(f'<a href="{esc(cf)}">cloudflare</a>')
        if gh:
            links.append(f'<a href="{esc(gh)}">github</a>')
        if dh.get("tag"):
            links.append(f'<span class="dim">docker:{esc(dh.get("tag"))}</span>')
        rows.append(
            "<tr>"
            f'<td><a href="/tile/{esc(slug)}"><strong>{esc(meta.get("title") or slug)}</strong></a>'
            f'<div class="dim">{esc(meta.get("description") or "")}</div>'
            f'<div class="dim mono">{esc(slug)}</div></td>'
            f'<td>{" · ".join(links)}</td>'
            "</tr>"
        )
    table = (
        "<table><thead><tr><th>Tile</th><th>Open / source</th></tr></thead><tbody>"
        + ("".join(rows) if rows else '<tr><td colspan="2" class="dim">No paste tiles yet.</td></tr>')
        + "</tbody></table>"
    )
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Paste tiles</title>
<style>
  :root {{ color-scheme:dark; --bg:#0b0f14; --line:#213043; --ink:#d8e2ec; --dim:#8fa3b8; --acc:#6fd3ff; }}
  body {{ margin:0; background:var(--bg); color:var(--ink); font:14px/1.55 system-ui,-apple-system,"Segoe UI",sans-serif; }}
  main {{ max-width:960px; margin:0 auto; padding:26px 20px 60px; }}
  h1 {{ margin:0 0 4px; font-size:1.5rem; }} a {{ color:var(--acc); text-decoration:none; }} a:hover {{ text-decoration:underline; }}
  .eyebrow {{ color:var(--dim); font-size:11px; letter-spacing:.16em; text-transform:uppercase; }}
  .sub {{ color:var(--dim); font-size:12px; margin-bottom:18px; }}
  table {{ width:100%; border-collapse:collapse; }} th,td {{ border-bottom:1px solid var(--line); padding:10px 8px; text-align:left; vertical-align:top; }}
  th {{ color:var(--dim); font-size:11px; text-transform:uppercase; letter-spacing:.06em; }}
  .dim {{ color:var(--dim); font-size:12px; }} .mono {{ font-family:ui-monospace,monospace; }}
  .links {{ margin-top:14px; font-size:12px; color:var(--dim); }}
</style>
</head>
<body>
<main>
  <div class="eyebrow">Kant paste · tiles</div>
  <h1>Paste tiles</h1>
  <div class="sub">{len(records)} tile(s) built from Kant pastes · rendered {esc(now)}</div>
  {table}
  <div class="links">JSON index: <code>/paste-tiles.json</code> · publish tool: <code>tools/publish-paste-tile.py</code></div>
</main>
</body>
</html>
"""


def main() -> int:
    try:
        json.load(sys.stdin)
    except Exception:
        pass
    try:
        respond(200, render())
    except Exception as exc:  # noqa: BLE001 - protocol says report, not crash
        respond(500, f"paste-tiles tile: {exc}", "text/plain; charset=utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
