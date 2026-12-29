# zos-pgvector

ZOS C-ABI plugin for Postgres + pgvector. It follows the existing `zos-*`
plugin conventions (`zos_plugin_*` exports, JSON config/input/output) and drives
PostgreSQL through `psql` so it has no Rust database dependency.

## Operations

| Operation | What it does |
|---|---|
| `health` | Checks connectivity and the installed `vector` extension version. |
| `init` | Creates `CREATE EXTENSION IF NOT EXISTS vector`, the object table (`embedding vector(dim)`), and an HNSW/IVFFlat index. |
| `embed` | Deterministic FNV-1a signed-token hash embedding (default dim 64). |
| `upsert` | Inserts/updates objects with content-derived or explicit embeddings. |
| `search` | Cosine nearest-neighbour search using `embedding <=> query::vector`, with `limit` and `min_score`. |
| `plan` | Runs `EXPLAIN (FORMAT JSON)` for the vector search (or a supplied read-only SQL query) and returns Postgres planner costs. With `plugin_catalog: true`, plans over `zos_plugin_tables`. |
| `estimate` | Estimates each ZOS plugin as a table (rows, bytes, 8 KiB pages, latency/scan speed, planner costs), upserts `zos_plugin_tables`, runs `ANALYZE`, and returns a real catalog plan. Supports `dry_run`, optional `probe`, and per-plugin `overrides`. |
| `mount` | Scans local mount roots (`~/tools`, `~/git`, `/mnt/data1/forgejo/repos` by default), discovers parquet files/datasets on disk (via `locate` and `pg_parquet` metadata), and loads their page/speed estimates into `zos_plugin_tables` for `plan`. Supports `mounts`, `parquet_paths`, `locate`, `max_duration_ms`, `max_entries`, and `dry_run`. |
| `plocate` | Feeds plocate databases (`/mnt/data3/locate/plocate.db` and `/mnt/data3/mlocate/plocate-home.db` by default; pass `/var/lib/plocate/plocate.db` explicitly with a longer budget) into `zos_plocate_paths`, classifies paths into chroot roots, writes `zos_chroots`, creates `zos_chroot_<name>_paths` views, and registers them in `zos_plugin_tables`. Supports `plocate_dbs`, `pattern`, `chroot_roots`, and `dry_run`. |
| `inodes` | Scans chroot roots (`zos chroot list` plus roots under `/mnt/data3/chroot/*/root` by default) without following symlinks, loads inode metadata into `zos_inodes`, writes `zos_chroots`, creates `zos_chroot_<name>` views, and registers them in `zos_plugin_tables`. Supports `roots`, `max_entries`, `max_duration_ms`, and `dry_run`. |
| `introspect` | Queries the ZOS registry (`zos list --json`) and host-loaded plugins (`zos plugin list --json`), merges them into `zos-plugin:<name>` objects, and upserts them into pgvector. Supports `dry_run` and pre-fetched `registry`/`plugins` inputs. |
| `refresh` | Compares current ZOS plugins with existing `kind = 'zos-plugin'` rows by fingerprint and loads only new/changed plugins; reports removed plugins and optionally prunes them. |
| `realtime` | Runs `refresh` in a bounded polling loop (`polls`, `interval_ms`, `max_duration_ms`) so pgvector can keep querying the ZOS host and loading new plugins. |
| `config`, `about`, `status`, `tile` | Metadata and redacted configuration. |

## Config

```json
{
  "psql": "psql",
  "dsn": "postgres://user:password@host:5432/db",
  "table": "zos_objects",
  "dim": 64,
  "index": "hnsw",
  "limit": 10,
  "catalog_table": "zos_plugin_tables",
  "zos": "zos",
  "mount_paths": ["~/tools", "~/git", "/mnt/data1/forgejo/repos"],
  "parquet_roots": ["~/git", "~/.local/state/zos"],
  "scan_max_duration_ms": 5000,
  "scan_max_entries": 100000,
  "locate_parquet": true,
  "plocate_dbs": ["/mnt/data3/locate/plocate.db", "/mnt/data3/mlocate/plocate-home.db"],
  "plocate_table": "zos_plocate_paths",
  "chroot_dir": "/mnt/data3/chroot",
  "chroot_table": "zos_chroots",
  "inode_table": "zos_inodes",
  "inode_max_entries": 2000000,
  "inode_max_duration_ms": 60000
}
```

- `dsn` falls back to `PGVECTOR_DSN` or `DATABASE_URL`; password credentials
  are redacted from every response.
- `psql` falls back to `PSQL` or `psql`.
- `zos` (or `zos_bin`) falls back to `ZOS_BIN` or `zos`; it is the CLI used for
  registry and host plugin discovery.
- `table` must be a safe SQL identifier; `index` is `hnsw`, `ivfflat`, or
  `none`; `dim` is clamped to `8..4096`.

## Example

```bash
cargo build --release --locked --manifest-path crates/zos-pgvector/Cargo.toml
zos invoke zos-pgvector health '{}'
zos invoke zos-pgvector init '{}'
zos invoke zos-pgvector upsert '{
  "objects":[{"id":"repo:src/lib.rs","path":"src/lib.rs","content":"...","source":"repo"}]
}'
zos invoke zos-pgvector search '{"query":"vector search planner","limit":10}'
zos invoke zos-pgvector plan '{"query":"vector search planner","limit":10}'
zos invoke zos-pgvector estimate '{"limit":10}'
zos invoke zos-pgvector plan '{"plugin_catalog":true,"order":"pages","limit":10}'
zos invoke zos-pgvector mount '{"limit":10}'
zos invoke zos-pgvector plocate '{}'
zos invoke zos-pgvector inodes '{}'
zos invoke zos-pgvector introspect '{}'
zos invoke zos-pgvector introspect '{"dry_run":true}'
zos invoke zos-pgvector refresh '{"prune":false}'
zos invoke zos-pgvector realtime '{"polls":10,"interval_ms":2000}'
```

`introspect` / `refresh` read the plugin registry and host list through the
`zos` CLI, or accept `registry` and `plugins` arrays directly. Plugin objects use
`id = "zos-plugin:<name>"`, `kind = "zos-plugin"`, and metadata including
`loaded`, `type`, `binary`, `binary_state`, `drivers`, `source`, and a content
`fingerprint` used by `refresh` to detect changes. `prune: true` deletes rows for
plugins that disappeared from the ZOS registry/host.

The `plan` result (`total_cost`, `plan_rows`, `node_type`) can be passed to
`zos-diagonalize enrich` as `postgres_plan` so the enrich cost planner accounts
for Postgres query cost when ranking vector matches. A `search` result can be
passed as `pgvector_matches`.

`estimate` creates and `ANALYZE`s `zos_plugin_tables` (plugin name, estimated
rows/pages, row/data bytes, latency, pages/rows per ms, speed source, and
PostgreSQL-style startup/total cost per row). Plugins are estimated as one row
per exported operation (or one row when unknown); pass `overrides` such as
`{"alpha":{"rows":1000,"row_bytes":512,"latency_ms":2.5}}` for observed data
depth/speed. `probe: true` measures `zos invoke <plugin> about '{}'` for loaded
plugins. The catalog table is then available to the PostgreSQL planner directly
or through `plan` with `{"plugin_catalog":true}`.

`mount` adds local filesystem mounts (type `mount`) and parquet files or
grouped parquet directories (type `parquet`) as rows in the same catalog table.
It scans `~/tools`, `~/git`, and `/mnt/data1/forgejo/repos` by default, uses `locate`
to find other parquet files on disk (small directories are individual entries;
large directories are sampled and grouped), reads parquet row metadata through
`CREATE EXTENSION pg_parquet` (`parquet.file_metadata`), and falls back to
filesystem size estimates if the extension is unavailable. Directory scans are
bounded by `max_duration_ms` and `max_entries` and mark `truncated: true` when
the budget is reached.

Schema created by `init`:

```sql
CREATE TABLE zos_objects (
  id text PRIMARY KEY,
  path text NOT NULL DEFAULT '',
  kind text NOT NULL DEFAULT 'object',
  source text NOT NULL DEFAULT '',
  content text NOT NULL DEFAULT '',
  metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
  embedding vector(64) NOT NULL
);
```

`plan` only accepts `SELECT`/`WITH` SQL supplied via `sql`; it never executes
mutating statements. `psql` is invoked with `-X -q -At -v ON_ERROR_STOP=1`.
`introspect`/`refresh` never load executable plugin code; they only read plugin
metadata through the `zos` CLI and store it as pgvector rows. `estimate` is also
metadata-only unless `probe: true` is requested.
