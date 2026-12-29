#!/usr/bin/env python3
"""Generate Markdown disk-usage reports from the zos-pgvector Postgres tables.

Usage:
  tools/disk-usage-reports.py [out-dir] [--paste]

Reports written:
  disk-usage-top-projects.md
  disk-usage-chroots.md
  disk-usage-git-projects.md
  disk-usage-code.md
  disk-usage-chats-posts.md
  disk-usage-urls-docs.md

With --paste, each report is posted through `zos paste post`.
"""

from __future__ import annotations

import datetime as dt
import importlib.util
import json
import subprocess
import sys
import urllib.parse
from pathlib import Path

TILE_SCRIPT = Path(__file__).with_name("disk-usage-tile.py")


def load_tile_module():
    spec = importlib.util.spec_from_file_location("disk_usage_tile", TILE_SCRIPT)
    module = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    spec.loader.exec_module(module)
    return module


tile = load_tile_module()


def load_trees():
    sql = r"""
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT chroot,
         concat_ws('/', nullif(split_part(rel_path, '/', 1), ''),
                        nullif(split_part(rel_path, '/', 2), ''),
                        nullif(split_part(rel_path, '/', 3), '')) AS tree,
         count(*)::bigint AS files,
         sum(size)::bigint AS bytes
  FROM zos_inodes
  WHERE kind = 'file'
  GROUP BY chroot, tree
  ORDER BY bytes DESC
  LIMIT 30
) t;
"""
    return tile.psql_json(sql)


def load_extensions():
    sql = r"""
SELECT coalesce(json_agg(t), '[]'::json) FROM (
  SELECT lower(substring(rel_path from '\.([A-Za-z0-9]+)$')) AS ext,
         count(*)::bigint AS files,
         sum(size)::bigint AS bytes
  FROM zos_inodes
  WHERE kind = 'file'
    AND rel_path ~* '\.(rs|py|nix|js|jsx|ts|tsx|c|h|cc|cpp|go|java|lean|sh|md|json|toml|yml|yaml|lock|txt|html|css)$'
    AND rel_path !~* '(^|/)(node_modules|target|\.git)/'
  GROUP BY 1
  ORDER BY bytes DESC
  LIMIT 25
) t;
"""
    return tile.psql_json(sql)


def esc(value) -> str:
    return str(value if value is not None else "").replace("|", "\\|").replace("\n", " ")


def md_table(headers, rows):
    lines = [
        "| " + " | ".join(headers) + " |",
        "| " + " | ".join("---" for _ in headers) + " |",
    ]
    for row in rows:
        lines.append("| " + " | ".join(esc(cell) for cell in row) + " |")
    return "\n".join(lines)


def md_link(url: str, text: str | None = None) -> str:
    label = text or url
    return f"[{esc(label)}]({esc(url)})"


def summary_lines(chroots, repos, counts, now):
    total_entries = sum(int(r.get("entries") or 0) for r in chroots)
    total_files = sum(int(r.get("files") or 0) for r in chroots)
    total_bytes = sum(int(r.get("bytes") or 0) for r in chroots)
    return [
        f"- Generated: {now}",
        f"- Source: Postgres `pgvector_example` tables `zos_inodes`, `zos_chroots`, `zos_plocate_paths`, `zos_plugin_tables`",
        f"- Chroots: {len(chroots)}",
        f"- Inode entries: {total_entries:,} ({total_files:,} files)",
        f"- Apparent file bytes: {total_bytes:,} ({tile.human_bytes(total_bytes)})",
        f"- Plocate paths loaded: {int(counts.get('plocate_paths') or 0):,}",
        f"- Git repositories shown: {len(repos)}",
    ]


def build_reports():
    chroots = tile.load_chroots()
    repos = tile.load_repos()
    code = tile.load_code()
    chats = tile.load_chats()
    urls = tile.load_urls(repos)
    counts = tile.load_counts()
    trees = load_trees()
    exts = load_extensions()
    now = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    summary = "\n".join(summary_lines(chroots, repos, counts, now))
    reports = {}

    # 1. Top projects
    top_repos = repos[:50]
    repo_rows = []
    for i, r in enumerate(top_repos, 1):
        repo = r.get("repo") or ""
        gh = tile.github_url(repo)
        repo_rows.append(
            [
                i,
                repo,
                r.get("chroot", ""),
                f"{int(r.get('files') or 0):,}",
                tile.human_bytes(r.get("bytes")),
                int(r.get("bytes") or 0),
                md_link(gh) if gh else "",
            ]
        )
    tree_rows = [
        [
            i,
            r.get("tree") or "",
            r.get("chroot", ""),
            f"{int(r.get('files') or 0):,}",
            tile.human_bytes(r.get("bytes")),
            int(r.get("bytes") or 0),
        ]
        for i, r in enumerate(trees[:25], 1)
    ]
    reports["disk-usage-top-projects.md"] = "\n".join(
        [
            "# Top projects by disk usage",
            "",
            summary,
            "",
            "Sizes are apparent file bytes from `zos_inodes` (not allocated block counts). Chroot paths may include bind-mounted mirrors, so the same bytes can appear more than once.",
            "",
            "## Top git projects",
            "",
            md_table(["#", "repository", "chroot", "files", "bytes", "bytes (raw)", "github"], repo_rows),
            "",
            "## Top large directory trees (3 levels)",
            "",
            md_table(["#", "tree", "chroot", "files", "bytes", "bytes (raw)"], tree_rows),
            "",
            "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=projects",
            "",
        ]
    )

    # 2. Chroots
    chroot_rows = [
        [
            r.get("chroot", ""),
            r.get("slug", ""),
            f"{int(r.get('entries') or 0):,}",
            f"{int(r.get('files') or 0):,}",
            f"{int(r.get('dirs') or 0):,}",
            f"{int(r.get('symlinks') or 0):,}",
            tile.human_bytes(r.get("bytes")),
            int(r.get("bytes") or 0),
            r.get("root", ""),
            f"zos_chroot_{r.get('slug', '')}",
        ]
        for r in chroots
    ]
    reports["disk-usage-chroots.md"] = "\n".join(
        [
            "# Disk usage by chroot",
            "",
            summary,
            "",
            md_table(
                ["chroot", "slug", "entries", "files", "dirs", "symlinks", "bytes", "bytes (raw)", "root", "inode view"],
                chroot_rows,
            ),
            "",
            "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=chroots",
            "",
        ]
    )

    # 3. Git projects
    git_rows = []
    for i, r in enumerate(repos, 1):
        repo = r.get("repo") or ""
        gh = tile.github_url(repo)
        ok = r.get("chroot") or ""
        git_rows.append(
            [
                i,
                repo,
                ok,
                f"{int(r.get('files') or 0):,}",
                tile.human_bytes(r.get("bytes")),
                int(r.get("bytes") or 0),
                md_link(gh) if gh else "",
                f"http://127.0.0.1:8090/tile/plocate?q={urllib.parse.quote(tile.repo_label(repo))}",
            ]
        )
    reports["disk-usage-git-projects.md"] = "\n".join(
        [
            "# Git projects by disk usage",
            "",
            summary,
            "",
            md_table(
                ["#", "repository", "chroot", "files", "bytes", "bytes (raw)", "github", "plocate"],
                git_rows,
            ),
            "",
            "Repositories are derived from `zos_inodes` paths containing `.git` (working-tree repos and bare `*.git` repos). GitHub links are shown when the path maps to github.com or `github_com__<owner>__<repo>`.",
            "",
            "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=projects",
            "",
        ]
    )

    # 4. Code footprint
    ext_rows = [
        [
            r.get("ext") or "",
            f"{int(r.get('files') or 0):,}",
            tile.human_bytes(r.get("bytes")),
            int(r.get("bytes") or 0),
        ]
        for r in exts
    ]
    code_rows = [
        [
            i,
            r.get("dir") or "",
            r.get("chroot", ""),
            f"{int(r.get('files') or 0):,}",
            tile.human_bytes(r.get("bytes")),
            int(r.get("bytes") or 0),
        ]
        for i, r in enumerate(code[:60], 1)
    ]
    reports["disk-usage-code.md"] = "\n".join(
        [
            "# Code footprint by disk usage",
            "",
            summary,
            "",
            "## Source bytes by extension",
            "",
            md_table(["extension", "files", "bytes", "bytes (raw)"], ext_rows),
            "",
            "## Top code directories",
            "",
            md_table(["#", "directory", "chroot", "files", "bytes", "bytes (raw)"], code_rows),
            "",
            "Excludes paths under `.git/`, `target/`, and `node_modules/`.",
            "",
            "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=code",
            "",
        ]
    )

    # 5. Chats / posts
    chat_rows = [
        [
            i,
            r.get("rel_path") or "",
            r.get("chroot", ""),
            r.get("kind", ""),
            tile.human_bytes(r.get("size")),
            int(r.get("size") or 0),
        ]
        for i, r in enumerate(chats, 1)
    ]
    reports["disk-usage-chats-posts.md"] = "\n".join(
        [
            "# Chats and posts on disk",
            "",
            summary,
            "",
            "Paths match chat/pastebin/spool/relay/rooms/posts (and `kant-pastebin`), excluding `.git/`, `target/`, and `node_modules/`.",
            "",
            md_table(["#", "path", "chroot", "kind", "bytes", "bytes (raw)"], chat_rows),
            "",
            "Live surfaces: http://127.0.0.1:8090/tile/disk-usage?tab=chats · http://127.0.0.1:8090/tile/pastebin-zos · http://127.0.0.1:8090/tile/plocate",
            "",
        ]
    )

    # 6. URLs / docs
    url_rows = []
    for i, r in enumerate(urls, 1):
        url = r.get("url") or ""
        context = " · ".join(x for x in [r.get("chroot") or "", r.get("repo") or ""] if x)
        url_rows.append(
            [
                i,
                md_link(url, url),
                r.get("source") or "",
                tile.human_bytes(r.get("size")),
                context,
            ]
        )
    reports["disk-usage-urls-docs.md"] = "\n".join(
        [
            "# URLs and docs on disk",
            "",
            summary,
            "",
            f"Extracted {len(urls)} URLs from project READMEs, `~/DOCS/*.md`, and README/docs/URL files indexed in `zos_inodes`.",
            "",
            md_table(["#", "URL", "source file", "file bytes", "context"], url_rows),
            "",
            "Live tile: http://127.0.0.1:8090/tile/disk-usage?tab=urls",
            "",
        ]
    )

    return reports


REPORT_META = {
    "disk-usage-top-projects.md": (
        "disk usage · top projects",
        "Top git projects and large directory trees by apparent file bytes from Postgres zos_inodes; includes GitHub links and raw byte counts.",
        "disk-usage,top-projects,git,pgvector,inodes,plocate",
    ),
    "disk-usage-chroots.md": (
        "disk usage · chroots",
        "Disk usage for all 17 chroot roots from Postgres zos_inodes/zos_chroots, including entries, files, dirs, symlinks, bytes and views.",
        "disk-usage,chroot,zos,pgvector,inodes",
    ),
    "disk-usage-git-projects.md": (
        "disk usage · git projects",
        "Top 80 git projects (working-tree and bare repos) by disk usage, with chroot, file counts, bytes, GitHub links and plocate search links.",
        "disk-usage,git,github,projects,pgvector,inodes",
    ),
    "disk-usage-code.md": (
        "disk usage · code footprint",
        "Source code footprint by extension and top code directories by disk usage, excluding .git, target and node_modules.",
        "disk-usage,code,footprint,pgvector,inodes",
    ),
    "disk-usage-chats-posts.md": (
        "disk usage · chats and posts",
        "Chat, pastebin, spool, relay and post paths on disk with sizes from zos_inodes, linked to the live pastebin/plocate tile surfaces.",
        "disk-usage,chats,pastebin,spool,posts,pgvector,inodes",
    ),
    "disk-usage-urls-docs.md": (
        "disk usage · URLs and docs",
        "URLs extracted from project READMEs, ~/DOCS and chroot documentation files, linked to their source file and on-disk size.",
        "disk-usage,urls,docs,readme,pgvector,inodes",
    ),
}


def paste_reports(out_dir: Path, reports):
    results = []
    for filename in sorted(reports):
        path = out_dir / filename
        title, description, keywords = REPORT_META.get(
            filename,
            (
                filename.removesuffix(".md").replace("-", " "),
                "Disk usage report from Postgres zos_inodes/zos_plocate_paths.",
                "disk-usage,pgvector,inodes,plocate",
            ),
        )
        proc = subprocess.run(
            [
                "zos",
                "paste",
                "post",
                "--title",
                title,
                "--description",
                description,
                "--keywords",
                keywords,
                "--file",
                str(path),
            ],
            capture_output=True,
            text=True,
        )
        item = {
            "file": filename,
            "title": title,
            "returncode": proc.returncode,
            "stdout": proc.stdout.strip(),
            "stderr": proc.stderr.strip(),
        }
        results.append(item)
        print(json.dumps(item), file=sys.stderr)
    return results


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    do_paste = "--paste" in sys.argv[1:]
    out_dir = Path(args[0] if args else "/tmp/disk-usage-reports")
    out_dir.mkdir(parents=True, exist_ok=True)
    reports = build_reports()
    for filename, content in reports.items():
        (out_dir / filename).write_text(content, encoding="utf-8")
        print(f"{out_dir / filename} ({len(content)} bytes)")
    if do_paste:
        results = paste_reports(out_dir, reports)
        (out_dir / "pastes.json").write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
        failed = [r for r in results if r["returncode"] != 0]
        if failed:
            print(f"{len(failed)} paste(s) failed", file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
