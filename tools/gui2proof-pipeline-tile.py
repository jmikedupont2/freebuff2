#!/usr/bin/env python3
"""gui2proof-pipeline tile: render the C4 PlantUML design post and its graph.

Reads one kant-tile/1 TileRequest JSON on stdin. Fetches the design paste,
renders every ```plantuml block to SVG with the zos-plantuml plugin (Rust
plantuml-core, no Java), and shows the graph metadata stored in the pastes
shmem pool.

Args:
  --paste <id>      design paste id (fallback: request query id/paste)
  --shmem <path>    shmem metadata path (default gui2proof/pipeline/design)
  --base <url>      pastebin base (default http://127.0.0.1:8090)
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import html
import json
import os
import re
import subprocess
import sys
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_BASE = "http://127.0.0.1:8090"
PLUGIN_CANDIDATES = [
    "/opt/gui2proof/libzos_plantuml.so",
    "/home/mdupont/zos-server/plugins/zos-plantuml/libzos_plantuml.so",
    "/home/mdupont/projects/freebuff2/crates/zos-plantuml/target/release/libzos_plantuml.so",
    "/mnt/data3/kant/pastebin-cidrefs/tiles/zos-plantuml/libzos_plantuml.so",
]
CACHE_DIR = Path(f"/tmp/gui2proof-pipeline-tile-cache-{os.getuid()}")
LETTA = "/home/mdupont/.local/bin/letta-ipld-memory"
SOCKET = "@ipld_car_shmem_data3_pastes"
SAFE_ID = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,180}$")


def esc(value: object) -> str:
    return html.escape(str(value if value is not None else ""), quote=True)


def load_plugin():
    """dlopen the zos-plantuml FFI plugin through the zos C ABI."""
    for p in PLUGIN_CANDIDATES:
        if not Path(p).is_file():
            continue
        lib = ctypes.CDLL(p)
        lib.zos_plugin_init.argtypes = [ctypes.c_char_p]
        lib.zos_plugin_init.restype = ctypes.c_void_p
        lib.zos_plugin_invoke.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p]
        lib.zos_plugin_invoke.restype = ctypes.c_void_p
        lib.zos_plugin_free_string.argtypes = [ctypes.c_void_p]
        lib.zos_plugin_free_string.restype = None
        lib.zos_plugin_destroy.argtypes = [ctypes.c_void_p]
        lib.zos_plugin_destroy.restype = None
        handle = lib.zos_plugin_init(b"{}")
        if handle:
            return lib, handle
    return None


def fetch_paste(paste_id: str, base: str) -> str:
    if not SAFE_ID.match(paste_id):
        raise ValueError(f"invalid paste id: {paste_id!r}")
    url = base.rstrip("/") + "/raw/" + urllib.parse.quote(paste_id)
    req = urllib.request.Request(url, headers={"User-Agent": "gui2proof-pipeline-tile/1"})
    with urllib.request.urlopen(req, timeout=20) as resp:
        return resp.read().decode("utf-8", "replace")


PLUGIN_STATE: dict = {"loaded": False, "value": None}


def render_puml(src: str) -> tuple[str, str]:
    """Return (svg, error). Cache by sha256 of the source.

    Renders through the zos-plantuml FFI plugin (plantuml-core, no Java).
    """
    digest = hashlib.sha256(src.encode("utf-8")).hexdigest()
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    cached = CACHE_DIR / f"plantuml-core-{digest}.svg"
    if cached.is_file():
        return cached.read_text(encoding="utf-8", errors="replace"), ""
    if not PLUGIN_STATE["loaded"]:
        try:
            PLUGIN_STATE["value"] = load_plugin()
        except Exception:  # noqa: BLE001
            PLUGIN_STATE["value"] = None
        PLUGIN_STATE["loaded"] = True
    plugin = PLUGIN_STATE["value"]
    if not plugin:
        return "", "zos-plantuml plugin missing (no shared library found)"
    lib, handle = plugin
    try:
        out_ptr = lib.zos_plugin_invoke(
            handle, b"render", json.dumps({"source": src}).encode("utf-8")
        )
    except Exception as exc:  # noqa: BLE001
        return "", f"zos-plantuml failed: {exc}"
    if not out_ptr:
        return "", "zos-plantuml returned no answer"
    try:
        text = ctypes.string_at(out_ptr).decode("utf-8", "replace")
    finally:
        lib.zos_plugin_free_string(out_ptr)
    try:
        result = json.loads(text)
    except ValueError:
        return "", f"zos-plantuml invalid response: {text[-500:]}"
    if not isinstance(result, dict) or not result.get("ok"):
        detail = result.get("error") if isinstance(result, dict) else text[-500:]
        return "", f"zos-plantuml error: {detail or 'unknown error'}"
    svg = result.get("svg") or ""
    if "<svg" not in svg:
        return "", f"zos-plantuml returned no svg: {text[-500:]}"
    cached.write_text(svg, encoding="utf-8")
    return svg, ""


def shmem_get(path: str) -> dict | None:
    if not Path(LETTA).is_file():
        return None
    env = dict(os.environ)
    env["IPLD_CAR_SOCKET_NAME"] = SOCKET
    try:
        proc = subprocess.run(
            [LETTA, "get", path], capture_output=True, env=env, timeout=20
        )
    except Exception:  # noqa: BLE001
        return None
    if proc.returncode != 0:
        return None
    try:
        return json.loads(proc.stdout.decode("utf-8", "replace"))
    except ValueError:
        return None


def extract_blocks(markdown: str) -> list[dict]:
    """Split the post into text and plantuml blocks, in order."""
    blocks: list[dict] = []
    pos = 0
    pattern = re.compile(r"```(?:plantuml|puml)\s*\n(.*?)```", re.S | re.I)
    for m in pattern.finditer(markdown):
        if m.start() > pos:
            blocks.append({"kind": "text", "text": markdown[pos:m.start()]})
        src = m.group(1).strip("\n")
        title = "diagram"
        first = src.splitlines()[0] if src else ""
        if first.startswith("@startuml"):
            title = first.replace("@startuml", "").strip() or "diagram"
        blocks.append({"kind": "puml", "title": title, "src": src})
        pos = m.end()
    if pos < len(markdown):
        blocks.append({"kind": "text", "text": markdown[pos:]})
    return blocks


def inline(text: str) -> str:
    text = esc(text)
    text = re.sub(r"`([^`]+)`", r"<code>\1</code>", text)
    text = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", text)
    return text


def render_text(text: str) -> str:
    out: list[str] = []
    for line in text.splitlines():
        s = line.strip()
        if not s:
            continue
        if s.startswith("#"):
            level = len(s) - len(s.lstrip("#"))
            out.append(f"<h{min(level + 1, 4)}>{inline(s.lstrip('#').strip())}</h{min(level + 1, 4)}>")
        elif s.startswith("|") and s.endswith("|"):
            if re.match(r"^\|[\s:|-]+\|$", s):
                continue
            cells = [inline(c.strip()) for c in s.strip("|").split("|")]
            out.append("<table><tr>" + "".join(f"<td>{c}</td>" for c in cells) + "</tr></table>")
        elif re.match(r"^\d+\.\s", s) or s.startswith("- "):
            out.append(f"<p class=\"item\">{inline(s)}</p>")
        else:
            out.append(f"<p>{inline(s)}</p>")
    return "\n".join(out)


def render_page(paste_id: str, markdown: str, metadata: dict | None) -> str:
    title = "gui2proof pipeline — C4 design"
    for line in markdown.splitlines():
        if line.startswith("# "):
            title = line[2:].strip()
            break
    blocks = extract_blocks(markdown)
    body: list[str] = []
    diagrams = 0
    for block in blocks:
        if block["kind"] == "puml":
            diagrams += 1
            svg, err = render_puml(block["src"])
            body.append(f'<section class="diagram" id="{esc(block["title"])}">')
            body.append(f'<div class="label">{esc(block["title"])}</div>')
            if svg:
                body.append(f'<div class="svg">{svg}</div>')
            else:
                body.append(f'<p class="err">{esc(err)}</p>')
            body.append("<details><summary>PlantUML source</summary><pre><code>"
                        + esc(block["src"]) + "</code></pre></details>")
            body.append("</section>")
        else:
            htmlpart = render_text(block["text"])
            if htmlpart:
                body.append(f'<section class="prose">{htmlpart}</section>')

    meta_html = ""
    if metadata:
        rows = []
        for key in ("post_id", "post_cid", "tile", "recording", "graph_prefix", "updated_at"):
            if metadata.get(key) is not None:
                rows.append(f"<tr><th>{esc(key)}</th><td><code>{esc(metadata[key])}</code></td></tr>")
        for list_key in ("sources", "storage"):
            items = metadata.get(list_key) or []
            if items:
                rows.append(f"<tr><th>{esc(list_key)}</th><td>{''.join(f'<code>{esc(i)}</code> ' for i in items)}</td></tr>")
        if rows:
            meta_html = "<h2>Recorded metadata (shmem + graph)</h2><table class=\"meta\">" + "".join(rows) + "</table>"

    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{esc(title)}</title>
<style>
  :root {{ color-scheme: dark; --bg:#0b0f14; --panel:#111923; --line:#213043; --ink:#d8e2ec; --dim:#8fa3b8; --acc:#6fd3ff; }}
  * {{ box-sizing:border-box; }}
  body {{ margin:0; background:var(--bg); color:var(--ink); font:15px/1.62 system-ui,-apple-system,"Segoe UI",sans-serif; }}
  main {{ max-width:1080px; margin:0 auto; padding:28px 20px 64px; }}
  header {{ border-bottom:1px solid var(--line); padding-bottom:14px; margin-bottom:18px; }}
  .eyebrow {{ color:var(--dim); font-size:11px; letter-spacing:.16em; text-transform:uppercase; }}
  h1 {{ margin:6px 0 8px; font-size:1.65rem; line-height:1.25; color:#eaf6ff; }}
  h2 {{ margin:26px 0 8px; font-size:1.15rem; color:#cfeaff; }}
  a {{ color:var(--acc); text-decoration:none; }}
  code {{ color:#ffd39b; background:#0d1520; padding:1px 4px; border-radius:3px; font-size:.9em; }}
  pre {{ background:#0a1119; border:1px solid var(--line); border-radius:7px; padding:12px; overflow:auto; }}
  .links a {{ margin-right:12px; font-size:13px; }}
  .diagram {{ background:#ffffff; border:1px solid #2a3a4d; border-radius:8px; margin:18px 0; overflow:hidden; }}
  .diagram .label {{ background:#111923; color:#cfeaff; font:600 12px/1.4 monospace; padding:7px 12px; border-bottom:1px solid #2a3a4d; }}
  .diagram .svg {{ overflow:auto; padding:10px; }}
  .diagram .svg svg {{ max-width:100%; height:auto; }}
  .diagram details {{ border-top:1px solid #2a3a4d; padding:6px 12px; background:#0e161f; }}
  .diagram summary {{ color:var(--dim); font-size:12px; cursor:pointer; }}
  .prose p {{ margin:7px 0; }}
  .item {{ margin:4px 0 4px 12px; }}
  .err {{ color:#ff9b9b; background:#2a1414; padding:8px 12px; margin:8px 12px; border-radius:6px; }}
  table {{ border-collapse:collapse; margin:12px 0; font-size:13px; }}
  table td, table th {{ border-bottom:1px solid var(--line); padding:5px 9px; text-align:left; }}
  table th {{ color:var(--dim); }}
  footer {{ margin-top:30px; border-top:1px solid var(--line); padding-top:10px; color:var(--dim); font-size:11.5px; }}
</style>
</head>
<body>
<main>
<header>
  <div class="eyebrow">Kant paste · live C4 design tile</div>
  <h1>{esc(title)}</h1>
  <div class="links">
    <a href="/pastebin/paste/{esc(paste_id)}">design post</a>
    <a href="/pastebin/raw/{esc(paste_id)}">raw source</a>
    <a href="/pastebin/tile/gui2proof-pipeline">this tile</a>
  </div>
</header>
{meta_html}
{''.join(body)}
<footer>{diagrams} PlantUML diagram(s) rendered live by the <code>zos-plantuml</code> plugin
(Rust plantuml-core, no Java). Metadata read from the pastes shmem pool at
<code>gui2proof/pipeline/design</code>.</footer>
</main>
</body>
</html>
"""


def respond(status: int, body: str, content_type: str = "text/html; charset=utf-8") -> None:
    json.dump({"status": status, "content_type": content_type, "headers": {}, "body": body}, sys.stdout)
    sys.stdout.write("\n")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--paste", dest="paste_id", default="")
    ap.add_argument("--shmem", default="gui2proof/pipeline/design")
    ap.add_argument("--base", default=os.environ.get("PASTEBIN_BASE", DEFAULT_BASE))
    args = ap.parse_args()
    try:
        request = json.load(sys.stdin)
    except Exception:
        request = {}
    query = request.get("query") or {}
    paste_id = args.paste_id or query.get("id") or query.get("paste") or str(request.get("path") or "").strip("/")
    if not paste_id:
        respond(500, "gui2proof-pipeline-tile: no paste id configured")
        return 0
    try:
        markdown = fetch_paste(paste_id, args.base)
    except Exception as exc:  # noqa: BLE001
        respond(404, f"gui2proof-pipeline-tile: {exc}")
        return 0
    metadata = shmem_get(args.shmem)
    page = render_page(paste_id, markdown, metadata)
    respond(200, page)
    return 0


if __name__ == "__main__":
    sys.exit(main())
