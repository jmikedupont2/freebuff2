#!/usr/bin/env python3
"""Render a Kant paste as a self-contained kant-tile/1 tile.

The provider reads one TileRequest JSON on stdin. The paste can be named by a
positional id, `--paste`, the request query `?id=...`, or the request path.
When no paste id is configured, the tile renders the local markdown file given
by `--file` (useful as a static tile source).

The same rendering functions are imported by tools/publish-paste-tile.py to
build static tiles for Cloudflare, GitHub Pages, and Docker Hub.
"""

from __future__ import annotations

import argparse
import datetime as dt
import html
import json
import os
import re
import sys
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_PASTEBIN_BASE = "http://127.0.0.1:8090"
LINK_BASE = os.environ.get("PASTE_TILE_LINK_BASE", "/pastebin")
SAFE_ID = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,180}$")


def esc(value: object) -> str:
    return html.escape(str(value if value is not None else ""), quote=True)


def inline_markdown(text: str) -> str:
    """Small, safe inline markdown renderer: code, links, bold, italics."""
    # Split code spans out first so their contents are never treated as markup.
    parts = re.split(r"(`[^`]+`)", text)
    out: list[str] = []
    for part in parts:
        if part.startswith("`") and part.endswith("`") and len(part) >= 2:
            out.append(f"<code>{esc(part[1:-1])}</code>")
            continue
        escaped = esc(part)

        def link(match: re.Match[str]) -> str:
            label = match.group(1)
            url = match.group(2)
            if not re.match(r"^(https?://|/|#|mailto:)", url, re.I):
                return match.group(0)
            return f'<a href="{url}" rel="noopener noreferrer">{label}</a>'

        escaped = re.sub(r"\[([^\]]+)\]\(([^)\s]+)\)", link, escaped)
        escaped = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", escaped)
        escaped = re.sub(r"(?<!\w)_([^_]+)_(?!\w)", r"<em>\1</em>", escaped)
        out.append(escaped)
    return "".join(out)


def split_table_row(line: str) -> list[str]:
    row = line.strip()
    if row.startswith("|"):
        row = row[1:]
    if row.endswith("|"):
        row = row[:-1]
    cells: list[str] = []
    cur: list[str] = []
    in_code = False
    for ch in row:
        if ch == "`":
            in_code = not in_code
            cur.append(ch)
        elif ch == "|" and not in_code:
            cells.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    cells.append("".join(cur).strip())
    return cells


def is_table_separator(line: str) -> bool:
    cells = split_table_row(line)
    return bool(cells) and all(re.match(r"^:?-{3,}:?$", c.strip()) for c in cells)


def markdown_to_html(markdown: str) -> str:
    lines = markdown.replace("\r\n", "\n").replace("\r", "\n").split("\n")
    out: list[str] = []
    i = 0
    n = len(lines)

    def close_list(kind: str) -> None:
        out.append(f"</{kind}>")

    list_kind: str | None = None
    while i < n:
        line = lines[i]
        stripped = line.strip()

        if stripped.startswith("```"):
            if list_kind:
                close_list(list_kind)
                list_kind = None
            lang = stripped[3:].strip()
            i += 1
            code_lines: list[str] = []
            while i < n and not lines[i].strip().startswith("```"):
                code_lines.append(lines[i])
                i += 1
            i += 1
            cls = f' class="language-{esc(lang)}"' if lang else ""
            out.append(f"<pre><code{cls}>{esc(chr(10).join(code_lines))}</code></pre>")
            continue

        if not stripped:
            if list_kind:
                close_list(list_kind)
                list_kind = None
            i += 1
            continue

        m = re.match(r"^(#{1,6})\s+(.*)$", stripped)
        if m:
            if list_kind:
                close_list(list_kind)
                list_kind = None
            level = len(m.group(1))
            out.append(f"<h{level}>{inline_markdown(m.group(2).strip())}</h{level}>")
            i += 1
            continue

        if re.match(r"^(\*\*\*|---+|___+)\s*$", stripped):
            if list_kind:
                close_list(list_kind)
                list_kind = None
            out.append("<hr>")
            i += 1
            continue

        # Pipe table: header row followed by a separator row.
        if "|" in line and i + 1 < n and is_table_separator(lines[i + 1]):
            if list_kind:
                close_list(list_kind)
                list_kind = None
            headers = split_table_row(line)
            i += 2
            rows: list[list[str]] = []
            while i < n and lines[i].strip() and "|" in lines[i]:
                rows.append(split_table_row(lines[i]))
                i += 1
            out.append("<table><thead><tr>")
            out.extend(f"<th>{inline_markdown(h)}</th>" for h in headers)
            out.append("</tr></thead><tbody>")
            for row in rows:
                row = (row + [""] * len(headers))[: len(headers)]
                out.append("<tr>" + "".join(f"<td>{inline_markdown(c)}</td>" for c in row) + "</tr>")
            out.append("</tbody></table>")
            continue

        m = re.match(r"^[-*+]\s+(.*)$", stripped)
        if m:
            if list_kind != "ul":
                if list_kind:
                    close_list(list_kind)
                out.append("<ul>")
                list_kind = "ul"
            out.append(f"<li>{inline_markdown(m.group(1))}</li>")
            i += 1
            continue

        m = re.match(r"^\d+[.)]\s+(.*)$", stripped)
        if m:
            if list_kind != "ol":
                if list_kind:
                    close_list(list_kind)
                out.append("<ol>")
                list_kind = "ol"
            out.append(f"<li>{inline_markdown(m.group(1))}</li>")
            i += 1
            continue

        if stripped.startswith("> "):
            if list_kind:
                close_list(list_kind)
                list_kind = None
            out.append(f"<blockquote>{inline_markdown(stripped[2:])}</blockquote>")
            i += 1
            continue

        if list_kind:
            close_list(list_kind)
            list_kind = None
        para = [stripped]
        i += 1
        while i < n and lines[i].strip():
            nxt = lines[i].strip()
            if (
                nxt.startswith(("#", "```", "- ", "* ", "+ ", "> "))
                or re.match(r"^\d+[.)]\s+", nxt)
                or re.match(r"^(\*\*\*|---+|___+)\s*$", nxt)
            ):
                break
            para.append(nxt)
            i += 1
        out.append(f"<p>{inline_markdown(' '.join(para))}</p>")

    if list_kind:
        close_list(list_kind)
    return "\n".join(out)


def fetch_paste(paste_id: str, base: str = DEFAULT_PASTEBIN_BASE) -> str:
    if not SAFE_ID.match(paste_id):
        raise ValueError(f"invalid paste id: {paste_id!r}")
    url = base.rstrip("/") + "/raw/" + urllib.parse.quote(paste_id)
    req = urllib.request.Request(url, headers={"User-Agent": "freebuff2-paste-tile/1"})
    with urllib.request.urlopen(req, timeout=20) as resp:
        return resp.read().decode("utf-8", "replace")


def derive_title(markdown: str) -> str:
    for line in markdown.splitlines():
        m = re.match(r"^#\s+(.+)$", line.strip())
        if m:
            return re.sub(r"[`*_]", "", m.group(1)).strip()
    return "Paste tile"


def render_page(
    title: str,
    markdown: str,
    *,
    source_paste: str = "",
    source_cid: str = "",
    paste_base: str = DEFAULT_PASTEBIN_BASE,
    link_base: str = LINK_BASE,
    extra_links: list[tuple[str, str]] | None = None,
    generated_at: str | None = None,
) -> str:
    body = markdown_to_html(markdown)
    now = generated_at or dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    meta: list[str] = []
    if source_paste:
        paste_url = f"{link_base.rstrip('/')}/paste/{urllib.parse.quote(source_paste)}"
        meta.append(f'<span>paste <a href="{esc(paste_url)}"><code>{esc(source_paste)}</code></a></span>')
    if source_cid:
        meta.append(f"<span>cid <code>{esc(source_cid)}</code></span>")
    meta.append(f"<span>rendered {esc(now)}</span>")
    links = []
    if source_paste:
        links.append(("raw paste", f"{link_base.rstrip('/')}/raw/{urllib.parse.quote(source_paste)}"))
    for label, url in extra_links or []:
        links.append((label, url))
    link_html = "".join(
        f'<a href="{esc(url)}" rel="noopener noreferrer">{esc(label)}</a>' for label, url in links
    )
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
  main {{ max-width:980px; margin:0 auto; padding:28px 20px 64px; }}
  header {{ border-bottom:1px solid var(--line); padding-bottom:16px; margin-bottom:22px; }}
  .eyebrow {{ color:var(--dim); font-size:11px; letter-spacing:.16em; text-transform:uppercase; }}
  h1 {{ margin:6px 0 8px; font-size:1.65rem; line-height:1.25; color:#eaf6ff; }}
  h2 {{ margin:30px 0 10px; font-size:1.2rem; color:#cfeaff; border-bottom:1px solid var(--line); padding-bottom:5px; }}
  h3 {{ margin:22px 0 8px; font-size:1.02rem; color:#cfeaff; }}
  p, li {{ color:#cdd9e5; }}
  a {{ color:var(--acc); text-decoration:none; }} a:hover {{ text-decoration:underline; }}
  code {{ color:#ffd39b; background:#0d1520; padding:1px 4px; border-radius:3px; font-size:.9em; }}
  pre {{ background:#0a1119; border:1px solid var(--line); border-radius:7px; padding:12px; overflow:auto; }}
  pre code {{ background:none; padding:0; color:#b9e7c8; }}
  table {{ width:100%; border-collapse:collapse; margin:12px 0 18px; font-size:13.5px; display:block; overflow-x:auto; }}
  th, td {{ border-bottom:1px solid var(--line); padding:7px 9px; text-align:left; vertical-align:top; }}
  th {{ color:var(--dim); font-size:11px; text-transform:uppercase; letter-spacing:.06em; }}
  blockquote {{ margin:12px 0; padding:8px 12px; border-left:3px solid var(--acc); background:var(--panel); }}
  hr {{ border:0; border-top:1px solid var(--line); margin:22px 0; }}
  .meta {{ display:flex; flex-wrap:wrap; gap:6px 14px; color:var(--dim); font-size:12px; }}
  .links {{ display:flex; flex-wrap:wrap; gap:8px 14px; margin-top:10px; font-size:12.5px; }}
  footer {{ margin-top:34px; border-top:1px solid var(--line); padding-top:12px; color:var(--dim); font-size:11.5px; }}
</style>
</head>
<body>
<main>
<header>
  <div class="eyebrow">Kant paste · tile</div>
  <h1>{esc(title)}</h1>
  <div class="meta">{''.join(meta)}</div>
  <div class="links">{link_html}</div>
</header>
<article>
{body}
</article>
<footer>
  Rendered from a Kant paste by <code>tools/paste-tile.py</code>.
  The static tile is publishable to Cloudflare, GitHub Pages, and Docker Hub.
</footer>
</main>
</body>
</html>
"""


def respond(status: int, body: str, content_type: str = "text/html; charset=utf-8") -> None:
    json.dump(
        {"status": status, "content_type": content_type, "headers": {}, "body": body},
        sys.stdout,
    )
    sys.stdout.write("\n")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("paste_pos", nargs="?", help="paste id (positional)")
    ap.add_argument("--paste", dest="paste_id", help="paste id to render")
    ap.add_argument("--file", help="markdown file to render when no paste id is given")
    ap.add_argument("--title", help="tile title")
    ap.add_argument("--base", default=os.environ.get("PASTEBIN_BASE", DEFAULT_PASTEBIN_BASE))
    ap.add_argument("--link-base", default=LINK_BASE)
    args = ap.parse_args()

    try:
        request = json.load(sys.stdin)
    except Exception:
        request = {}
    query = request.get("query") or {}
    path = str(request.get("path") or "").strip("/")
    paste_id = args.paste_id or args.paste_pos or query.get("id") or query.get("paste") or path
    if isinstance(paste_id, (list, tuple)):
        paste_id = paste_id[0] if paste_id else ""
    paste_id = str(paste_id or "").strip()

    try:
        if paste_id:
            content = fetch_paste(paste_id, args.base)
            title = args.title or derive_title(content)
        elif args.file:
            content = Path(args.file).read_text(encoding="utf-8")
            title = args.title or derive_title(content)
        else:
            raise ValueError("no paste id or markdown file configured")
    except Exception as exc:  # noqa: BLE001 - protocol says report, not crash
        respond(404, f"paste-tile: {exc}", "text/plain; charset=utf-8")
        return 0

    page = render_page(
        title,
        content,
        source_paste=paste_id,
        paste_base=args.base,
        link_base=args.link_base,
    )
    respond(200, page)
    return 0


if __name__ == "__main__":
    sys.exit(main())
