# ZOS diagonalize (`zos-diagonalize`)

`zos-diagonalize` reconstructs an old project version as a template using the
best matching code from new sources (local trees or GitHub repositories). It
is a Rust C-ABI ZOS plugin (`libzos_diagonalize.so`) with a CLI- and FFI-free
library layout matching the other `zos-*` plugins.

## The DNA model

1. **Old template** — a directory or git revision (`template_rev`) supplies the
   project skeleton, file list, and custom code that must survive.
2. **New sources** — one or more local directories or git/GitHub repositories.
   Multiple sources are ranked independently for every template file, so
   different files can take their best parts from different repositories.
3. **Goals** — headings and action-oriented list items in old/new Markdown docs
   are merged with explicit `goals` input. Duplicate goals are merged and their
   provenance (`old`, `new` source label, `input`) is preserved; fuzzy old↔new
   matches are reported.
4. **Diagonal alignment** — each template file is scored against candidate
   source files by path affinity, full-file token similarity, and a weighted
   longest-common-subsequence-style diagonal alignment of lines. Braces and
   other single-token lines are ignored during alignment.
5. **Reconstruction** — `mosaic` (default) replaces aligned template lines with
   the best source's lines, inserts source-only lines where the template has an
   aligned gap, and keeps unmatched template lines. `file` replaces the whole
   file with the best source. Files below `min_score` stay unchanged.

## Operations

- `goals` — enrich goals and return `old_goals`, `new_goals`, `input_goals`,
  `enriched_goals`, `goal_matches`, and counts.
- `enrich` — scan template/source files as objects and rank them by
  `associated`, `affine`, `similar`, and `vector` scores. The SPARQL-style cost
  planner emits `scan`/`join`/`orderBy` algebra and cost estimates; optional
  `pgvector_matches` and `postgres_plan` inputs supply pgvector neighbor scores
  and Postgres `EXPLAIN` costs (see `docs/ZOS_PGVECTOR.md`).
- `diagonalize` — plan only; returns per-file candidates and selected actions.
- `reconstruct` — writes `<out_dir>/tree/`, `<out_dir>/report.json`, and
  `<out_dir>/GOALS.enriched.md`.
- `inspect` — returns the saved report.
- `config`, `about`, `status`, `tile` — metadata and non-secret config.

## Source resolution

- Local path: used directly.
- GitHub shorthand `owner/repo`: becomes `https://github.com/owner/repo.git`.
- Git URL (`https://`, `ssh://`, `git@`, `file://`, ...): cloned shallowly
  (`--depth 1`), optionally `--branch <ref>` (falls back to clone + detached
  checkout). Remote checkouts live under `<out_dir>/.sources/`.
- `source#ref` or `{"url": "...", "ref": "..."}` selects a branch, tag, or ref.
- Credentials in URLs are redacted from reports/config output.

## Scoring and limits

- `path_score = 0.45` same path, `0.22` same basename (or path-token Jaccard ×
  0.18), plus `0.05` same extension.
- `content_similarity` = Jaccard similarity of file tokens.
- `alignment_coverage` = aligned line pairs / min(old lines, new lines).
- `score = path_score + 0.35*content + 0.25*coverage + 0.03 quality bonus`.
- Default `min_score = 0.22`; default alignment cap is 600 lines per file.
- A file is only eligible when content similarity ≥ 0.06, at least 2 lines
  align, or it has the same path with some token overlap.
- Limits: files up to 512 KiB, up to 4000 text files per tree, `alignment_lines`
  clamped to 50..4000, and out_dir is cleared only for `<out_dir>/tree`.
- Symlinks, binaries, `.git`, `target`, build/vendor dirs, `publish`, and
  package/artifact files are skipped.

## Enrich verb

`enrich` treats every text file in the template and sources as an object:

- **associated** — path/basename/directory overlap, symbol references, and
  content overlap for a seed object; token/path overlap for a text query.
- **affine** — cosine similarity of mean-centered FNV-1a hash embeddings
  (affine/centered vectors), clamped to `0..1`.
- **similar** — lexical token Jaccard plus path affinity.
- **vector** — cosine similarity of local hash embeddings, or the score from
  `pgvector_matches` when supplied; `use_pgvector_only` ignores local fallback.

The cost planner normalizes requested mode weights, orders scans by estimated
cost per row, joins on object id/path (dropping the seed self), and ranks by
`sum(effective_weight * score)`. A supplied `postgres_plan` calibrates the
vector-mode cost and weight using `total_cost / max(plan_rows, 1)`.

```bash
zos invoke zos-diagonalize enrich '{
  "template": "/path/to/old",
  "source": "/path/to/new",
  "query": "affine vector search",
  "limit": 10,
  "pgvector_matches": [{"id": "best:src/lib.rs", "score": 0.91}],
  "postgres_plan": {"total_cost": 12.5, "plan_rows": 10, "node_type": "Seq Scan"}
}'
```

## Output layout

```
<out_dir>/
  tree/                 reconstructed project (template files + optional new files)
  report.json           config, goals, summary, per-file candidates and actions
  GOALS.enriched.md     merged goals with provenance badges
  .sources/             cached clones for remote sources
```

## Example

```bash
cargo build --release --locked --manifest-path crates/zos-diagonalize/Cargo.toml
zos invoke zos-diagonalize reconstruct '{
  "root": "/home/user/projects/freebuff2",
  "template_rev": "HEAD~5",
  "sources": [
    "jmikedupont2/freebuff2",
    "/home/user/projects/freebuff2"
  ],
  "out_dir": ".../publish/work/diagonalize",
  "strategy": "mosaic"
}'
zos invoke zos-diagonalize inspect '{"out_dir":".../publish/work/diagonalize"}'
```

The plugin is tested/built in `pipelight.toml`, both GitHub workflows, and the
artifact registry (`/nix/zos-diagonalize.nix`). It does not modify the old
template or push anything; apply a reconstructed file only after reviewing the
report.
