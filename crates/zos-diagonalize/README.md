# zos-diagonalize

ZOS C-ABI plugin that treats an old project tree as a DNA template, finds the
best matching parts in new local or GitHub code, enriches project goals from
old and new docs, and reconstructs the template into a fresh output tree.

## Operations

| Operation | What it does |
|---|---|
| `goals` | Extract goals from old/new Markdown docs plus explicit `goals`, merge duplicates, and report old↔new goal matches. |
| `enrich` | Find associated objects, affine matches, lexical similar objects, and vector neighbors; rank them with the SPARQL-style cost planner, optionally using `pgvector_matches` and `postgres_plan` from `zos-pgvector`. |
| `diagonalize` | Plan only: align every template file against all sources and return candidate scores, selected source, and planned action. |
| `reconstruct` | Plan and write `<out_dir>/tree/`, `<out_dir>/report.json`, and `<out_dir>/GOALS.enriched.md`. |
| `inspect` | Read and return an existing `report.json`. |
| `config`, `about`, `status`, `tile` | Plugin metadata and effective non-secret configuration. |

## Inputs

```json
{
  "template": "/path/to/old-tree-or-git-repo",
  "template_rev": "optional-git-revision",
  "source": "owner/repo",
  "sources": [
    "/path/to/local/source",
    {"url": "https://github.com/owner/repo.git", "ref": "main", "label": "upstream"}
  ],
  "out_dir": "/path/to/output",
  "strategy": "mosaic",
  "min_score": 0.22,
  "include_new_files": false,
  "goals": ["extra explicit goal"]
}
```

`enrich` uses `template`/`sources` objects and these additional inputs:

```json
{
  "query": "affine vector search",
  "object": "optional/seed/path",
  "modes": ["associated", "affine", "similar", "vector"],
  "weights": {"associated": 0.3, "affine": 0.2, "similar": 0.25, "vector": 0.25},
  "limit": 10,
  "vector_dim": 64,
  "pgvector_matches": [{"id": "repo:src/lib.rs", "score": 0.91}],
  "postgres_plan": {"total_cost": 12.5, "plan_rows": 10, "node_type": "Seq Scan"},
  "use_pgvector_only": false
}
```

The planner emits SPARQL-style `scan`/`join`/`orderBy` algebra, normalizes mode weights, calibrates vector cost from the Postgres planner, and ranks results by weighted mode scores.

- `template` defaults to `root`; `template_rev` reads the old version from git
  without checking it out.
- Sources may be local directories, GitHub `owner/repo` shorthand, or any git
  URL (`file://`, `https://`, `ssh://`, ...), optionally with `#ref` or a
  `ref` field. Remote sources are cloned once into `<out_dir>/.sources/`.
- `strategy: "mosaic"` (default) replaces diagonally aligned lines with the
  best source and inserts new lines only where the template has a gap, keeping
  unmatched template lines as the backbone.
- `strategy: "file"` replaces the whole template file with the best source.
- `include_new_files` copies source files that have no template counterpart.
- Reconstruction never writes into the template or source tree.

## Build and use

```bash
cargo build --release --locked --manifest-path crates/zos-diagonalize/Cargo.toml
zos invoke zos-diagonalize diagonalize '{
  "root": "/path/to/freebuff2",
  "template_rev": "HEAD~5",
  "source": "jmikedupont2/freebuff2",
  "out_dir": "publish/work/diagonalize"
}'
zos invoke zos-diagonalize reconstruct '{
  "template_rev": "HEAD~5",
  "source": "jmikedupont2/freebuff2",
  "out_dir": "publish/work/diagonalize"
}'
zos invoke zos-diagonalize goals '{"source": "/path/to/new-code"}'
```

The report records per-file candidate scores, path/content/alignment scores,
the selected source, changed/inserted/kept line counts, goal enrichment, and
the output paths. Files over 512 KiB, binaries, symlinks, and build/vendor
directories are skipped.
