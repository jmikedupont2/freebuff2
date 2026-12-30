# ZOS pgvector (`zos-pgvector`)

`zos-pgvector` is the Postgres + pgvector bridge for the enrich verb in
`zos-diagonalize`. It embeds objects deterministically, stores them in a
pgvector table, searches by cosine distance, exposes the Postgres query planner
through `EXPLAIN (FORMAT JSON)`, and estimates ZOS plugins as planner table
statistics measured in 8 KiB pages.

## Operations

### `embed`

```json
{"text":"affine vector search","dim":64}
```

Returns a normalized FNV-1a signed-token hash embedding. The same algorithm is
used by `zos-diagonalize enrich` when no Postgres matches are supplied, so local
and database vector scores are comparable.

### `init`

Creates the `vector` extension, `zos_objects` table, and index:

```sql
CREATE EXTENSION IF NOT EXISTS vector;
CREATE TABLE IF NOT EXISTS zos_objects (
  id text PRIMARY KEY,
  path text NOT NULL DEFAULT '',
  kind text NOT NULL DEFAULT 'object',
  source text NOT NULL DEFAULT '',
  content text NOT NULL DEFAULT '',
  metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
  embedding vector(64) NOT NULL
);
CREATE INDEX IF NOT EXISTS zos_objects_embedding_idx
  ON zos_objects USING hnsw (embedding vector_cosine_ops);
```

`index` can be `hnsw`, `ivfflat`, or `none`.

### `upsert`

```json
{"objects":[{"id":"repo:src/lib.rs","path":"src/lib.rs","kind":"rust","source":"repo","content":"..."}]}
```

`id` defaults to `path` or `source:path`; `embedding` can be supplied explicitly
or is derived from `content`. At most 500 objects per call.

### `search`

```json
{"query":"affine vector search","limit":10,"min_score":0.0}
```

Uses `1 - (embedding <=> query::vector)` for cosine similarity, orders by
pgvector distance, and returns `results` with `id`, `path`, `kind`, `source`,
`score`, and `metadata`.

### `introspect`

Queries the ZOS plugin sources and feeds every plugin into pgvector as an
object:

- `zos list --json` — the full plugin registry (type, binary, binary state,
  drivers).
- `zos plugin list --json` — plugins loaded by the ZOS host (name, version,
  description).

Plugins are merged by name and stored as:

```json
{
  "id": "zos-plugin:planner",
  "path": "/path/to/binary-or-plugins/planner",
  "kind": "zos-plugin",
  "source": "zos-server or zos-registry",
  "content": "ZOS plugin planner\nversion: 0.1.0\ndescription: ...\nloaded: true\n...",
  "metadata": {
    "name": "planner", "loaded": true, "type": "ffi",
    "binary_state": "ok", "drivers": ["zos"],
    "fingerprint": "..."
  }
}
```

Options: `dry_run: true` returns the generated objects without touching
Postgres; `include_registry` / `include_host` disable one source; `registry`
and `plugins` input arrays override the CLI (useful when feeding pre-collected
introspection data). `zos` config (fallback `ZOS_BIN`) selects the CLI.

### `refresh`

Runs the same discovery, queries existing `kind = 'zos-plugin'` rows for their
`metadata.fingerprint`, and upserts only new or changed plugins. Returns
`new`, `updated`, `unchanged`, `removed`, `upserted`, and per-plugin `events`.
`force: true` upserts everything; `prune: true` deletes rows for plugins no
longer in the registry/host (default reports them without deleting).

### `realtime`

Polls `refresh` repeatedly so pgvector keeps querying the ZOS host and loading
new plugins:

```json
{"polls":10,"interval_ms":2000,"max_duration_ms":30000,"prune":false}
```

`polls` is capped at 60, `interval_ms` at 60000, `max_duration_ms` at 300000.
The result includes `calls`, `total_new`, `total_updated`, `total_removed`,
per-poll `snapshots`, aggregated `events` tagged with `poll`, and the `last`
refresh result. `watch` is accepted as an alias.

### `estimate`

Estimates each ZOS plugin as a table in pages of data and writes the results to
the `zos_plugin_tables` catalog table (config `catalog_table`):

- `rows` is the number of exported operations discovered from metadata or a
  probe response, or `1` when no operation list is known.
- `row_bytes`, `data_bytes`, and `pages` use plugin content/metadata plus any
  probe response; pages are 8 KiB (`page_size` can be overridden in input).
- `latency_ms` and scan speed come from an optional `probe: true` call to
  `zos invoke <plugin> about '{}'`, or from per-plugin `overrides`; otherwise
  the estimate uses fixed planner-style startup/page/tuple timings. The
  `speed_source` field is `measured`, `observed`, or `estimated`.
- `startup_cost`, `total_cost`, and `cost_per_row` use PostgreSQL-style
  constants (`seq_page_cost=1.0`, `cpu_tuple_cost=0.01`,
  `cpu_operator_cost=0.0025`).

The table is created if missing, upserted, and `ANALYZE`d so the PostgreSQL
planner can use it like any other table. The response includes the full
`tables` array plus `catalog_plan`, a real `EXPLAIN (FORMAT JSON)` of the
catalog query.

```json
{
  "probe": false,
  "dry_run": false,
  "page_size": 8192,
  "limit": 10,
  "order": "cost",
  "include_unloaded": false,
  "overrides": {
    "planner": {"rows": 12000, "row_bytes": 256, "latency_ms": 1.4}
  }
}
```

`overrides` accepts `rows`, `row_bytes`, `pages`, `data_bytes`, `operations`,
and `latency_ms` keyed by plugin name or `zos-plugin:<name>`. Options: `dry_run`
skips all SQL; `probe`/`measure` enables the metadata probe; `probe_operation`
defaults to `about`; `order` is `cost`, `pages`, `rows`, `latency`, or `name`.

### `mount`

Mounts local data sources into the planner catalog table (`zos_plugin_tables`):

```json
{
  "mounts": [
    "~/tools",
    "~/git",
    {"path": "/mnt/data1/forgejo/repos", "name": "forgejo", "kind": "forgejo"}
  ],
  "parquet_paths": ["~/git/master-list.parquet"],
  "locate": true,
  "max_duration_ms": 5000,
  "max_entries": 100000,
  "dry_run": false,
  "limit": 10,
  "order": "pages"
}
```

- Default mounts are `~/tools` (kind `git-cache`), `~/git` (kind `git-mirror`),
  and `/mnt/data1/forgejo/repos` (kind `forgejo`). Missing default roots are reported
  in `missing_mounts`; an explicitly supplied missing path is an error.
- Directory scans count files, directories, symlinks, `.git` directories, and
  bytes without following symlinks. They respect `max_duration_ms` (default
  5000) and `max_entries` (default 100000) and set `truncated: true` if the
  budget stops the walk. Scan elapsed time becomes the measured `latency_ms`
  (`speed_source: "measured"`).
- Parquet discovery combines files under the mounts, `parquet_paths`,
  `parquet_roots` (default `~/git`, `~/.local/state/zos`,
  `~/.local/share/toolchain-analysis`), and, when `locate` is true, all
  non-noise `*.parquet` paths from `locate`. Directories with at most
  `parquet_group_threshold` (default 8) files produce individual entries; larger
  directories produce one sampled dataset entry (`metadata.grouped: true`) to
  avoid loading millions of tiles/shards individually.
- Parquet row counts come from `CREATE EXTENSION IF NOT EXISTS pg_parquet` and
  `parquet.file_metadata(path)`. If pg_parquet is unavailable, rows are
  estimated from file size and `metadata_backend` reports `filesystem`.
  `pages` uses 8 KiB pages from file bytes; `plan` with
  `{"plugin_catalog":true}` then includes the mounted sources.
- Entries are stored with `plugin`/`id` prefixed `mount:` or `parquet:` and
  `type` set to `mount` or `parquet`; existing plugin estimate rows are left
  intact.

### `plocate` and `inodes`

Feeds the filesystem indexes into Postgres as queryable tables so the chroot
systems can be queried directly:

```bash
zos invoke zos-pgvector plocate '{}'
zos invoke zos-pgvector inodes '{}'
```

- `plocate` runs `plocate -d <db> -0 -r <pattern>` for each configured database
  (default `/mnt/data3/locate/plocate.db` and `/mnt/data3/mlocate/plocate-home.db`; `/var/lib/plocate/plocate.db` is 1.2 GB and can be passed explicitly with a longer budget),
  loads `path`, `dirname`, `basename`, `depth`, `chroot`, `rel_path`, and
  `source_db` into `zos_plocate_paths`, and creates one
  `zos_chroot_<name>_paths` view per chroot root.
- `inodes` scans chroot roots discovered from `zos chroot list --json` and
  `/mnt/data3/chroot/*/root`, does not follow symlinks, skips descending into
  different filesystems, and loads `inode`, `dev`, `mode`, `nlink`, `uid`,
  `gid`, `size`, `blocks`, timestamps, `kind`, and `symlink_target` into
  `zos_inodes`. Each root gets a `zos_chroot_<name>` view.
- Both operations upsert `zos_chroots` metadata (`name`, `root`, `slug`,
  `toplevel`, `deployed_at`, `installed`) and register their tables and
  per-chroot views in `zos_plugin_tables`, so `plan {"plugin_catalog":true}`
  sees them alongside plugins and parquet sources.
- Use `roots`/`chroot_roots` to add extra chroot trees (for example
  `/mnt/data3/chroot-ci` or `/mnt/data3/chroot-zos-plugin`), and
  `max_entries`/`max_duration_ms` to bound the inode walk. `dry_run: true`
  skips all SQL.

### `plan`

Same inputs as `search` (or a read-only `sql` starting with `SELECT`/`WITH`).
Runs `EXPLAIN (FORMAT JSON)` and returns:

```json
{
  "total_cost": 12.5,
  "startup_cost": 0.0,
  "plan_rows": 10,
  "node_type": "Seq Scan",
  "plan": { "...": "full Postgres plan" },
  "sql": "EXPLAIN (FORMAT JSON) SELECT ..."
}
```

Set `plugin_catalog: true` (or `catalog` / `plugin_tables`) to plan over the
plugin estimate catalog instead of a vector search. It accepts `limit`, `order`
(`cost`, `pages`, `rows`, `latency`, `name`), and `include_unloaded`:

```bash
zos invoke zos-pgvector estimate '{"limit":5}'
zos invoke zos-pgvector plan '{"plugin_catalog":true,"order":"pages","limit":5}'
```

The generated SQL is also usable directly, e.g.
`SELECT plugin, estimated_pages, rows_per_ms, total_cost FROM zos_plugin_tables ORDER BY total_cost LIMIT 10`.

## Enrich integration

```bash
# 1. Store objects after upserting them.
zos invoke zos-pgvector search '{"query":"vector search","limit":20}' > search.json
zos invoke zos-pgvector plan   '{"query":"vector search","limit":20}' > plan.json

# 2. Enrich from template/source objects with associated, affine, similar,
#    and vector modes. Pass pgvector results + Postgres planner cost.
zos invoke zos-diagonalize enrich '{
  "template": "/path/to/old",
  "sources": ["/path/to/new"],
  "query": "vector search planner",
  "limit": 10,
  "pgvector_matches": [...],
  "postgres_plan": {"total_cost": 12.5, "plan_rows": 10, "node_type": "Seq Scan"}
}'
```

The enrich SPARQL-style cost planner uses `postgres_plan` to calibrate the
vector-mode cost factor and orders its algebra (`scan`/`join`/`orderBy`) by
estimated cost. A `plan` result from `plugin_catalog: true` can be passed the
same way when the query should be costed against plugin table estimates.

## ZOS plugin introspection and realtime refresh

```bash
# Full feed of all registry + host-loaded plugins into pgvector.
zos invoke zos-pgvector introspect '{}'
# Or inspect the generated objects without writing.
zos invoke zos-pgvector introspect '{"dry_run":true}'
# Incremental: load only new/changed plugins.
zos invoke zos-pgvector refresh '{}'
# Poll the ZOS host and load new plugins as they appear.
zos invoke zos-pgvector realtime '{"polls":10,"interval_ms":2000}'
# Feed pre-collected introspection data directly.
zos invoke zos-pgvector introspect '{
  "registry": [{"name":"p","version":"0.1.0","type":"ffi"}],
  "plugins": [{"name":"p","version":"0.1.0","description":"loaded"}]
}'
```

`introspect` and `refresh` only read plugin metadata through the `zos` CLI; they
never execute plugin binaries. `estimate` is metadata-only by default too; only
`probe: true` executes `zos invoke <plugin> about '{}'` for loaded plugins.
`mount` only reads local directory metadata and parquet footers/metadata
through pg_parquet (or `locate` path names); it does not copy parquet rows into
Postgres. `plocate` copies plocate path names and `inodes` copies filesystem
inode metadata into dedicated Postgres tables (`zos_plocate_paths` and
`zos_inodes`) plus per-chroot views; neither follows symlinks or modifies files.
Discovered plugin objects are stored in the same `zos_objects` table, so
`search`, `plan`, and `zos-diagonalize enrich` can query plugins alongside code
and document objects by text or embedding, while `estimate` exposes their table
depth and speed through `zos_plugin_tables` for the PostgreSQL planner.

## Disk usage tile

`crates/zos-disk-usage` is the Rust implementation of the disk-usage tile and
reports (replaces the old Python exec tile). It builds three outputs from one
source:

- `libzos_disk_usage.so` — native ZOS FFI cdylib plugin (`zos invoke zos-disk-usage ...`).
- `zos-disk-usage` — native ELF binary for `kant-tile/1` exec requests, snapshots, and Markdown reports.
- `zos_disk_usage.wasm` (`assets/disk-usage.wasm`) — wasm module for the Cloudflare Worker server-side render and the Cloudflare static client (`assets/disk-usage.html` + `assets/disk-usage.js`).

The tile renders a merged **Projects** tab (top git repositories by size, with
GitHub/plocate links), chroot disk usage, code directories,
chat/pastebin/spool paths, and URLs extracted from README/docs files on disk.
The old `?tab=git` alias maps to `?tab=projects`. The mount descriptor is
`deploy/disk-usage.tile.mount.json` (installed as `/tile/disk-usage` in the
local tile mounts):

```bash
cargo build --release --locked --features cli --manifest-path crates/zos-disk-usage/Cargo.toml
echo '{"mount":"disk-usage","query":{"tab":"projects","q":"chroot-ci"}}' \
  | crates/zos-disk-usage/target/release/zos-disk-usage
curl -fsS 'http://127.0.0.1:8090/tile/disk-usage?fresh=1'

# Worker/static snapshot + Markdown reports
crates/zos-disk-usage/target/release/zos-disk-usage snapshot --out assets/disk-usage-data.json
crates/zos-disk-usage/target/release/zos-disk-usage reports /tmp/disk-usage-reports
```

Native queries `zos_inodes`, `zos_chroots`, `zos_plocate_paths`, and
`zos_plugin_tables` with parallel workers disabled. When run by the tile host
service user (`kant`), the Postgres role must have `SELECT` on those tables
(the local setup grants `kant` read-only access). Results are cached in
`/tmp/disk-usage-tile-data-<uid>.json` for 30 seconds. The wasm module has no
Postgres access: it renders the JSON snapshot produced by the native binary and
is used by Worker `/tile/disk-usage` and by the static client at `/disk-usage`
(`/disk-usage.wasm` + `/disk-usage-data.json`).

### Share disk data in a private chat

`crates/kant-share` is the reusable native share helper for plugins. It reuses
`crates/ipfs-core` for invites, room ids, and witnessed chat lines, and keeps
the same `KZPUB1` / `KZC1` formats as `kant-chat` and the browser loader.

`zos-disk-usage share` captures the live JSON snapshot (or input `data`),
encrypts it with a fresh 32-byte XChaCha20-Poly1305 key, publishes only the
ciphertext as a raw CIDv1 in the IPFS Worker assets, creates a fresh private
room, and posts one `KZPUB1 <json>` key-share line. It returns an invite link
(`https://<worker>/loader#<kzinvite>`). The room secret stays in the link
fragment and in the local state file (mode 0600). A recipient opens the link,
chats in the room, and decrypts the disk data in the browser; or uses the
native CLI:

```bash
# dry run, no network/deploy
crates/zos-disk-usage/target/release/zos-disk-usage share --dry-run --state /tmp/du-chat.json
# live share (defaults to the ipfs-public Worker/loader; state in
# ~/.config/zos/disk-usage-chat.json or ZOS_DISK_USAGE_CHAT)
crates/zos-disk-usage/target/release/zos-disk-usage share --fresh --as alice --out /tmp/share.json
crates/zos-disk-usage/target/release/zos-disk-usage join '<invite-link>' --state /tmp/friend.json --as bob
crates/zos-disk-usage/target/release/zos-disk-usage read --state /tmp/friend.json
crates/zos-disk-usage/target/release/zos-disk-usage fetch --state /tmp/friend.json --out /tmp/disk.json
```

Plugin operations `share`, `join`, `read`, `fetch`, and `invite` take the same
JSON fields (`state`, `relay`, `loader`, `peer`/`as`, `cf_root`, `cf_url`,
`ipfs_url`, `dry_run`, `new_room`, `deploy`, `key`, `nonce`). Environment
overrides: `ZOS_DISK_USAGE_CHAT`/`ZOS_SHARE_STATE`, `ZOS_SHARE_RELAY`,
`ZOS_SHARE_LOADER`, `IPFS_PUBLIC_ROOT`, `IPFS_PUBLIC_BASE`,
`KANT_SOPS_REGISTRY`, `IPFS_URL`. Use `--no-deploy` (`deploy: false`) to stage
the ciphertext without running `wrangler deploy`.

## Safety and configuration

- `dsn` is read from config, `PGVECTOR_DSN`, or `DATABASE_URL`; responses redact
  passwords.
- `table` and `catalog_table` are validated as `[A-Za-z_][A-Za-z0-9_]{0,62}`.
- SQL values are quoted as literals; vectors are validated numeric arrays of
  the configured dimension.
- `psql` runs with `-X -q -At -v ON_ERROR_STOP=1`; failures return stderr.
- `plan` refuses non-read-only `sql`.
- The plugin is built/tested by `pipelight`, both workflows, and the artifact
  registry (`/nix/zos-pgvector.nix`).
