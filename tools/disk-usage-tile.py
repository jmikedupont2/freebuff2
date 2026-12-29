#!/usr/bin/env python3
"""kant-tile/1 exec provider: disk usage linked to chats, code, git and URLs.

Reads one TileRequest JSON on stdin and returns a rendered HTML page. The data
comes live from the zos-pgvector Postgres tables (`zos_inodes`,
`zos_plocate_paths`, `zos_chroots`).

    echo '{"mount":"disk-usage","query":{"q":"chroot-ci"}}' | tools/disk-usage-tile.py
"""

from __future__ import annotations

import datetime as dt
import glob
import html
import json
import os
import pwd
import re
import shutil
import subprocess
import sys
import time
import urllib.parse
from pathlib import Path

PSQL = os.environ.get("PSQL", "psql")
CURRENT_USER = pwd.getpwuid(os.getuid()).pw_name
DSN = (
    os.environ.get("PGVECTOR_DSN")
    or os.environ.get("DATABASE_URL")
    or f"dbname=pgvector_example user={CURRENT_USER}"
)
NO_PARALLEL = "SET max_parallel_workers_per_gather = 0; SET max_parallel_workers = 0; "
URL_RE = re.compile(r"https?://[^\s<>\"'\\)\]}]+")
CODE_EXT_RE = r"\.(rs|py|nix|js|jsx|ts|tsx|c|h|cc|cpp|go|java|lean|sh)$"
CACHE_TTL_SECONDS = 30
CACHE_PATH = Path(f"/tmp/disk-usage-tile-data-{os.getuid()}.json")


def esc(value) -> str:
    return html.escape(str(value if value is not None else ""))


def human_bytes(n) -> str:
    n = float(n or 0)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if abs(n) < 1024 or unit == "TB":
            if unit == "B":
                return f"{int(n)} B"
            return f"{n:.1f} {unit}"
        n /= 1024
    return f"{n:.1f} TB"


def compact(value, limit: int = 120) -> str:
    text = str(value or "")
    return text if len(text) <= limit else text[: limit - 1] + "…"


def psql_json(sql: str, timeout: float = 30.0):
    if shutil.which(PSQL) is None and not os.path.exists(PSQL):
        raise RuntimeError(f"psql executable not found: {PSQL}")
    proc = subprocess.run(
        [
            PSQL,
            "-w",
            "-X",
            "-q",
            "-At",
            "-v",
            "ON_ERROR_STOP=1",
            f"--dbname={DSN}",
            "-c",
            NO_PARALLEL + sql,
        ],
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout or "").strip()
        raise RuntimeError(f"psql failed ({proc.returncode}): {detail[:500]}")
    out = proc.stdout.strip()
    if not out:
        return []
    try:
        return json.loads(out)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"psql returned invalid JSON: {out[:300]}") from exc


def load_chroots():
    sql = r"""
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT i.chroot,
         coalesce(c.slug, '') AS slug,
         coalesce(c.root, '') AS root,
         count(*) AS entries,
         count(*) FILTER (WHERE i.kind = 'file') AS files,
         count(*) FILTER (WHERE i.kind = 'dir') AS dirs,
         count(*) FILTER (WHERE i.kind = 'symlink') AS symlinks,
         coalesce(sum(i.size) FILTER (WHERE i.kind = 'file'), 0)::bigint AS bytes
  FROM zos_inodes i
  LEFT JOIN zos_chroots c ON c.name = i.chroot
  GROUP BY i.chroot, c.slug, c.root
  ORDER BY bytes DESC, entries DESC
) t;
"""
    return psql_json(sql)


def load_repos():
    sql = r"""
WITH g AS (
  SELECT chroot, size, kind,
         CASE
           WHEN rel_path ~ '/\.git(/|$)' THEN regexp_replace(rel_path, '/\.git(/.*)?$', '')
           WHEN rel_path ~ '\.git/objects(/|$)' THEN regexp_replace(rel_path, '/objects(/.*)?$', '')
           ELSE regexp_replace(rel_path, '\.git$', '')
         END AS repo
  FROM zos_inodes
  WHERE (rel_path ~ '/\.git(/|$)' OR rel_path ~ '\.git/objects(/|$)' OR rel_path ~ '\.git$')
    AND rel_path !~ '(^|/)(target|node_modules)/'
)
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot, repo,
         count(*) FILTER (WHERE kind = 'file')::bigint AS files,
         coalesce(sum(size) FILTER (WHERE kind = 'file'), 0)::bigint AS bytes
  FROM g
  GROUP BY chroot, repo
  HAVING coalesce(sum(size) FILTER (WHERE kind = 'file'), 0) > 0
  ORDER BY bytes DESC
  LIMIT 80
) t;
"""
    return psql_json(sql)


def load_code():
    sql = r"""
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot,
         regexp_replace(rel_path, '/[^/]+$', '') AS dir,
         count(*)::bigint AS files,
         sum(size)::bigint AS bytes
  FROM zos_inodes
  WHERE kind = 'file'
    AND rel_path ~* '""" + CODE_EXT_RE + r"""'
    AND rel_path !~* '(^|/)(node_modules|target|\.git)/'
  GROUP BY chroot, dir
  ORDER BY bytes DESC
  LIMIT 60
) t;
"""
    return psql_json(sql)


def load_chats():
    sql = r"""
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot, rel_path, kind, size
  FROM zos_inodes
  WHERE (rel_path ~* '(^|/)(chat|chats|pastebin|paste|spool|relay|rooms?|posts?)(/|$)'
         OR rel_path ILIKE '%kant-pastebin%')
    AND rel_path !~* '(^|/)(node_modules|target|\.git)/'
  ORDER BY size DESC
  LIMIT 80
) t;
"""
    return psql_json(sql)


def load_doc_candidates():
    sql = r"""
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot, root, rel_path, size
  FROM zos_inodes
  WHERE kind = 'file'
    AND size BETWEEN 32 AND 262144
    AND (rel_path ~* '(^|/)(readme|readme\..*|index\.html|urls?\.(json|txt)|links?\.(json|txt)|docs?\.(md|html|txt))$'
         OR rel_path ~* '\.(md|mdx|html)$')
    AND rel_path !~* '(^|/)(node_modules|target|\.git|site-packages|vendor|dist|build)/'
  ORDER BY size DESC
  LIMIT 60
) t;
"""
    return psql_json(sql)


def load_counts():
    sql = r"""
SELECT json_build_object(
  'plocate_paths', (SELECT count(*) FROM zos_plocate_paths),
  'inode_pages', (SELECT coalesce(max(estimated_pages), 0) FROM zos_plugin_tables WHERE type = 'inodes')
);
"""
    data = psql_json(sql)
    if isinstance(data, list):
        return data[0] if data and isinstance(data[0], dict) else {}
    return data if isinstance(data, dict) else {}


def github_url(repo: str) -> str | None:
    repo = (repo or "").rstrip("/")
    patterns = [
        r"github\.com/([^/]+)/([^/]+?)(?:\.git)?$",
        r"github_com__([^/]+?)__([^/]+?)(?:\.git)?$",
    ]
    for pat in patterns:
        m = re.search(pat, repo)
        if m:
            owner, name = m.group(1), m.group(2)
            if owner and name:
                return f"https://github.com/{owner}/{name}"
    return None


def repo_label(repo: str) -> str:
    repo = (repo or "").rstrip("/")
    if not repo:
        return "—"
    return repo.rsplit("/", 1)[-1]


def clean_url(url: str) -> str:
    return url.rstrip(".,;:")


def extract_urls(text: str):
    seen = set()
    for match in URL_RE.finditer(text):
        url = clean_url(match.group(0))
        if url not in seen:
            seen.add(url)
            yield url


def load_urls(repos):
    items = []
    seen_urls = set()
    sources = []

    # Host docs and project READMEs.
    host_paths = []
    for pattern in (
        "/home/mdupont/projects/*/README.md",
        "/home/mdupont/projects/freebuff2/docs/*.md",
        "/home/mdupont/DOCS/*.md",
    ):
        host_paths.extend(glob.glob(pattern))
    host_paths = sorted(set(host_paths))[:120]
    for raw in host_paths:
        p = Path(raw)
        try:
            if not p.is_file():
                continue
            size = p.stat().st_size
            if size > 262144:
                continue
            text = p.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        label = str(p)
        chroot = ""
        rel_path = label
        repo = ""
        sources.append((label, chroot, rel_path, size, repo, text))

    # README/docs/URL files inside chroots.
    for row in load_doc_candidates():
        root = row.get("root") or ""
        rel = row.get("rel_path") or ""
        full = os.path.join(root.rstrip("/"), rel.lstrip("/"))
        try:
            p = Path(full)
            if not p.is_file():
                continue
            size = p.stat().st_size
            if size > 262144:
                continue
            text = p.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        related = ""
        for r in repos:
            rp = r.get("repo") or ""
            if rp and (rel == rp or rel.startswith(rp.rstrip("/") + "/")):
                related = repo_label(rp)
                break
        sources.append((full, row.get("chroot") or "", rel, size, related, text))

    for label, chroot, rel_path, size, repo, text in sources:
        for url in extract_urls(text):
            if url in seen_urls:
                continue
            seen_urls.add(url)
            items.append(
                {
                    "url": url,
                    "source": label,
                    "rel_path": rel_path,
                    "chroot": chroot,
                    "size": size,
                    "repo": repo,
                }
            )
            if len(items) >= 80:
                return items
    return items


def load_data(force: bool = False):
    now = time.time()
    if not force:
        try:
            cached = json.loads(CACHE_PATH.read_text(encoding="utf-8"))
            if now - float(cached.get("at", 0)) < CACHE_TTL_SECONDS:
                return cached["data"]
        except (OSError, ValueError, KeyError, TypeError):
            pass

    chroots = load_chroots()
    repos = load_repos()
    code = load_code()
    chats = load_chats()
    counts = load_counts()
    urls = load_urls(repos)
    data = {
        "chroots": chroots,
        "repos": repos,
        "code": code,
        "chats": chats,
        "counts": counts,
        "urls": urls,
    }
    try:
        tmp = CACHE_PATH.with_suffix(f".{os.getpid()}.tmp")
        tmp.write_text(json.dumps({"at": now, "data": data}), encoding="utf-8")
        os.replace(tmp, CACHE_PATH)
    except OSError:
        pass
    return data


def render_page(chroots, repos, code, chats, urls, counts, q="", tab="all"):
    total_entries = sum(int(r.get("entries") or 0) for r in chroots)
    total_bytes = sum(int(r.get("bytes") or 0) for r in chroots)
    total_files = sum(int(r.get("files") or 0) for r in chroots)
    max_bytes = max([int(r.get("bytes") or 0) for r in chroots] + [1])
    plocate_paths = int(counts.get("plocate_paths") or 0)
    now = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    tabs = [
        ("all", "All"),
        ("projects", "Projects"),
        ("chroots", "Chroots"),
        ("code", "Code"),
        ("chats", "Chats / posts"),
        ("urls", "URLs / docs"),
    ]
    nav = "\n".join(
        f'<button class="tab" data-tab="{key}" aria-pressed="{"true" if key == tab else "false"}">{label}</button>'
        for key, label in tabs
    )

    def rows(items, renderer):
        return "\n".join(renderer(i) for i in items)

    def badge(text):
        return f'<span class="badge">{esc(text)}</span>'

    chroot_rows = rows(
        chroots,
        lambda r: (
            f'<tr class="row" data-section="chroots" data-search="{esc((r.get("chroot") or "") + " " + (r.get("root") or ""))}">'
            f'<td><a class="mono" href="/tile/plocate?q={urllib.parse.quote(str(r.get("chroot") or ""))}">{esc(r.get("chroot"))}</a>'
            f'{(" " + badge(r.get("slug"))) if r.get("slug") else ""}'
            f'<div class="subpath">{esc(r.get("root"))}</div></td>'
            f'<td class="num">{int(r.get("entries") or 0):,}</td>'
            f'<td class="num">{int(r.get("files") or 0):,}</td>'
            f'<td class="num">{human_bytes(r.get("bytes"))}<div class="bar"><span style="width:{100 * int(r.get("bytes") or 0) / max_bytes:.1f}%"></span></div></td>'
            f'</tr>'
        ),
    )

    max_project_bytes = max([int(r.get("bytes") or 0) for r in repos[:20]] + [1])

    def project_row(r):
        repo = r.get("repo") or ""
        gh = github_url(repo)
        link = (
            f'<a href="{esc(gh)}" target="_blank" rel="noopener noreferrer">{esc(repo_label(repo))}</a>'
            if gh
            else f'<span class="mono">{esc(repo_label(repo))}</span>'
        )
        bytes_val = int(r.get("bytes") or 0)
        pct = 100 * bytes_val / max_project_bytes
        return (
            f'<tr class="row" data-section="projects" data-search="{esc(repo + " " + (r.get("chroot") or "") + " " + (gh or ""))}">'
            f'<td>{link}<div class="subpath">{esc(compact(repo, 150))}</div></td>'
            f'<td>{esc(r.get("chroot"))}</td>'
            f'<td class="num">{int(r.get("files") or 0):,}</td>'
            f'<td class="num">{human_bytes(r.get("bytes"))}<div class="bar"><span style="width:{pct:.1f}%"></span></div></td>'
            f'<td><a href="/tile/plocate?q={urllib.parse.quote(repo_label(repo))}">search</a></td>'
            f'</tr>'
        )

    def code_row(r):
        d = r.get("dir") or ""
        base = d.rsplit("/", 1)[-1] or d
        return (
            f'<tr class="row" data-section="code" data-search="{esc(d + " " + (r.get("chroot") or ""))}">'
            f'<td><span class="mono">{esc(compact(d, 140))}</span></td>'
            f'<td>{esc(r.get("chroot"))}</td>'
            f'<td class="num">{int(r.get("files") or 0):,}</td>'
            f'<td class="num">{human_bytes(r.get("bytes"))}</td>'
            f'<td><a href="/tile/plocate?q={urllib.parse.quote(base)}">search</a></td>'
            f'</tr>'
        )

    def chat_row(r):
        rel = r.get("rel_path") or ""
        base = rel.rsplit("/", 1)[-1] or rel
        return (
            f'<tr class="row" data-section="chats" data-search="{esc(rel + " " + (r.get("chroot") or ""))}">'
            f'<td><span class="mono">{esc(compact(rel, 140))}</span></td>'
            f'<td>{esc(r.get("chroot"))}</td>'
            f'<td>{esc(r.get("kind"))}</td>'
            f'<td class="num">{human_bytes(r.get("size"))}</td>'
            f'<td><a href="/tile/plocate?q={urllib.parse.quote(base)}">locate</a> · '
            f'<a href="/tile/pastebin-zos">pastebin</a> · <a href="/chat">chat</a></td>'
            f'</tr>'
        )

    def url_row(r):
        url = r.get("url") or ""
        src = r.get("source") or ""
        repo = r.get("repo") or ""
        context = " · ".join(x for x in [r.get("chroot") or "", repo] if x)
        return (
            f'<tr class="row" data-section="urls" data-search="{esc(url + " " + src + " " + context)}">'
            f'<td><a href="{esc(url)}" target="_blank" rel="noopener noreferrer">{esc(compact(url, 110))}</a>'
            f'{("<div class=subpath>" + esc(context) + "</div>") if context else ""}</td>'
            f'<td><span class="mono">{esc(compact(src, 150))}</span></td>'
            f'<td class="num">{human_bytes(r.get("size"))}</td>'
            f'</tr>'
        )

    def table(section, headers, body, numeric=()):
        head_parts = []
        for h in headers:
            cls = ' class="num"' if h in numeric else ""
            head_parts.append(f"<th{cls}>{h}</th>")
        heads = "".join(head_parts)
        if not body:
            body = f'<tr><td class="dim" colspan="{len(headers)}">no rows</td></tr>'
        return (
            f'<table data-section-table="{section}"><thead><tr>{heads}</tr></thead>'
            f"<tbody>{body}</tbody></table>"
        )

    body = f"""
<header>
  <div class="eyebrow">ZOS · Postgres · pgvector</div>
  <h1>disk usage <span class="dim">— chats, code, git projects, URLs</span></h1>
  <div class="sub">Live from <code>zos_inodes</code> + <code>zos_plocate_paths</code> · {now}</div>
  <div class="chips">
    <div class="chip"><b>{len(chroots)}</b><span>chroots</span></div>
    <div class="chip"><b>{human_bytes(total_bytes)}</b><span>file bytes</span></div>
    <div class="chip"><b>{total_entries:,}</b><span>inode entries</span></div>
    <div class="chip"><b>{total_files:,}</b><span>files</span></div>
    <div class="chip"><b>{len(repos)}</b><span>git repos shown</span></div>
    <div class="chip"><b>{plocate_paths:,}</b><span>plocate paths</span></div>
  </div>
  <div class="bar links">
    <a href="/tile/diskgraph">diskgraph</a>
    <a href="/tile/plocate">plocate</a>
    <a href="/tile/pastebin-zos">pastebin tile</a>
    <a href="/chat">chat</a>
    <a href="/selfhost">selfhost board</a>
  </div>
</header>

<div class="controls">
  <input id="q" type="search" value="{esc(q)}" placeholder="filter paths, repos, URLs, chroots…" autocomplete="off">
  <div class="tabs">{nav}</div>
</div>

<section data-section="projects">
  <h2>Projects <span class="dim">· git repositories by disk usage (top {len(repos)})</span></h2>
  {table("projects", ["repository", "chroot", "files", "bytes", ""], rows(repos, project_row), ("files", "bytes"))}
</section>

<section data-section="chroots">
  <h2>Disk usage by chroot</h2>
  {table("chroots", ["chroot / root", "entries", "files", "bytes"], chroot_rows, ("entries", "files", "bytes"))}
</section>

<section data-section="code">
  <h2>Code directories <span class="dim">· source extensions by bytes</span></h2>
  {table("code", ["directory", "chroot", "files", "bytes", ""], rows(code, code_row), ("files", "bytes"))}
</section>

<section data-section="chats">
  <h2>Chats / posts on disk <span class="dim">· pastebin, spool, relay, room paths</span></h2>
  <p class="hint">Match these paths to live surfaces: <a href="/tile/pastebin-zos">pastebin tile</a>, <a href="/tile/plocate">plocate search</a>, <a href="/chat">chat</a>.</p>
  {table("chats", ["path", "chroot", "kind", "bytes", "links"], rows(chats, chat_row), ("bytes",))}
</section>

<section data-section="urls">
  <h2>URLs / docs <span class="dim">· links extracted from README/docs files on disk</span></h2>
  {table("urls", ["URL", "source file on disk", "size"], rows(urls, url_row), ("size",))}
</section>

<footer>
  tile: <code>/tile/disk-usage</code> · provider: exec · queries <code>zos_inodes</code>, <code>zos_chroots</code>, <code>zos_plocate_paths</code>
  · git repositories are matched by <code>.git</code> paths; host doc URLs include project READMEs and <code>~/DOCS</code>.
  · add <code>?fresh=1</code> to bypass the 30s cache.
</footer>
"""

    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>disk usage · chats, code, git projects, URLs</title>
<style>
  :root {{ color-scheme: dark; --bg:#0b0d10; --panel:#111620; --line:#1d2740; --ink:#d7dde5; --dim:#8fa6bb; --acc:#6fd3ff; --hot:#ff8a5c; --ok:#5ce08a; }}
  * {{ box-sizing: border-box; }}
  body {{ margin:0; padding:18px; background:var(--bg); color:var(--ink); font:13px/1.45 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace; }}
  a {{ color:var(--acc); text-decoration:none; }} a:hover {{ text-decoration:underline; }}
  header {{ margin-bottom:14px; }}
  .eyebrow {{ color:var(--dim); font-size:10px; letter-spacing:.16em; text-transform:uppercase; }}
  h1 {{ font-size:17px; font-weight:500; letter-spacing:.03em; margin:4px 0 2px; }}
  h2 {{ font-size:13px; margin:20px 0 8px; color:#cfe7f5; }}
  .dim,.hint,.sub,.subpath {{ color:var(--dim); }}
  .sub {{ font-size:12px; }} .hint {{ font-size:11px; margin:-2px 0 8px; }}
  .subpath {{ font-size:11px; margin-top:2px; word-break:break-all; }}
  .chips {{ display:flex; flex-wrap:wrap; gap:8px; margin:12px 0 8px; }}
  .chip {{ background:var(--panel); border:1px solid var(--line); border-radius:6px; padding:7px 11px; min-width:105px; }}
  .chip b {{ display:block; font-size:16px; color:var(--acc); font-weight:600; }}
  .chip span {{ color:var(--dim); font-size:10px; }}
  .links {{ display:flex; flex-wrap:wrap; gap:12px; margin:6px 0 0; font-size:12px; }}
  .controls {{ position:sticky; top:0; z-index:3; background:var(--bg); padding:8px 0 10px; border-bottom:1px solid var(--line); }}
  input[type=search] {{ width:min(520px,100%); background:var(--panel); border:1px solid var(--line); color:var(--ink); border-radius:6px; padding:7px 10px; font:inherit; }}
  .tabs {{ display:flex; flex-wrap:wrap; gap:6px; margin-top:8px; }}
  button.tab {{ background:var(--panel); border:1px solid var(--line); color:var(--dim); border-radius:6px; padding:5px 9px; font:inherit; cursor:pointer; }}
  button.tab[aria-pressed=true] {{ background:var(--acc); color:#05131c; border-color:var(--acc); font-weight:600; }}
  table {{ width:100%; border-collapse:collapse; margin-bottom:4px; }}
  th {{ position:sticky; top:92px; background:var(--bg); color:var(--dim); font-size:10px; font-weight:400; letter-spacing:.08em; text-transform:uppercase; text-align:left; padding:7px 8px; border-bottom:1px solid var(--line); }}
  th.num, td.num {{ text-align:right; white-space:nowrap; }}
  td {{ padding:6px 8px; border-bottom:1px solid #131a26; vertical-align:top; }}
  tr.row:hover {{ background:#0f151f; }}
  .mono {{ word-break:break-word; }}
  .badge {{ display:inline-block; margin-left:6px; padding:1px 5px; border:1px solid var(--line); border-radius:3px; color:var(--dim); font-size:10px; }}
  .bar {{ height:3px; margin-top:4px; background:#172132; border-radius:2px; overflow:hidden; min-width:70px; }}
  .bar span {{ display:block; height:100%; background:var(--acc); }}
  section[hidden], tr[hidden] {{ display:none; }}
  footer {{ color:var(--dim); font-size:11px; margin-top:22px; padding-top:9px; border-top:1px solid var(--line); }}
  code {{ color:#9fd3a0; }}
</style>
</head>
<body>
{body}
<script>
(function () {{
  const q = document.getElementById('q');
  const tabs = Array.from(document.querySelectorAll('button.tab'));
  const sections = Array.from(document.querySelectorAll('section[data-section]'));
  const rows = Array.from(document.querySelectorAll('tr.row'));
  let active = {json.dumps(tab)};
  function apply() {{
    const needle = (q.value || '').trim().toLowerCase();
    rows.forEach(r => {{
      const hay = (r.dataset.search || '').toLowerCase();
      const sec = r.dataset.section || '';
      const visible = (active === 'all' || sec === active) && (!needle || hay.includes(needle));
      r.hidden = !visible;
    }});
    sections.forEach(s => {{
      const sec = s.dataset.section;
      s.hidden = !(active === 'all' || sec === active);
      if (!s.hidden) {{
        const hasVisible = Array.from(s.querySelectorAll('tr.row')).some(r => !r.hidden);
        const empty = s.querySelector('.empty');
        if (hasVisible && empty) empty.remove();
      }}
    }});
  }}
  tabs.forEach(btn => btn.addEventListener('click', () => {{
    active = btn.dataset.tab || 'all';
    tabs.forEach(b => b.setAttribute('aria-pressed', b === btn ? 'true' : 'false'));
    apply();
  }}));
  q.addEventListener('input', apply);
  apply();
}})();
</script>
</body>
</html>"""


def respond(status: int, body: str, content_type: str = "text/html; charset=utf-8") -> None:
    json.dump(
        {"status": status, "content_type": content_type, "headers": {}, "body": body},
        sys.stdout,
    )
    sys.stdout.write("\n")


def error_page(message: str) -> str:
    return f"""<!doctype html><html><head><meta charset="utf-8"><title>disk usage tile error</title>
<style>body{{font-family:ui-monospace,monospace;background:#0b0d10;color:#d7dde5;padding:24px}}code{{color:#ff8a5c;white-space:pre-wrap}}</style>
</head><body><h1>disk usage tile</h1><p class="dim">Could not load Postgres disk data.</p><pre><code>{esc(message)}</code></pre></body></html>"""


def main() -> int:
    try:
        request = json.load(sys.stdin)
    except Exception as exc:  # noqa: BLE001 - protocol says report, not crash
        respond(400, f"bad TileRequest: {exc}", "text/plain; charset=utf-8")
        return 0

    query = request.get("query") or {}
    q = str(query.get("q", "")).strip()
    tab = str(query.get("tab", "all")).strip()
    if tab == "git":
        tab = "projects"
    if tab not in {"all", "projects", "chroots", "code", "chats", "urls"}:
        tab = "all"
    force = str(query.get("fresh", "")).strip().lower() in {"1", "true", "yes", "on"}

    try:
        data = load_data(force=force)
    except Exception as exc:  # noqa: BLE001
        respond(503, error_page(str(exc)))
        return 0

    page = render_page(
        data["chroots"],
        data["repos"],
        data["code"],
        data["chats"],
        data["urls"],
        data["counts"],
        q=q,
        tab=tab,
    )
    respond(200, page)
    return 0


if __name__ == "__main__":
    sys.exit(main())
