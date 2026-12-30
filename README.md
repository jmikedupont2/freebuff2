# freebuff2

A small collection of source fragments from the Kant pastebin ecosystem —
the berth allocator, the Theseus overlay root tool, and the browser "door"
client — plus the deployment map and publish tooling for getting this source
onto the public IPFS, Cloudflare, and Nora registries.

## Contents

| Path | What it is |
|---|---|
| `src/berths.rs` | Per-process berth registry: unique zone/port (`127.64.<zone>.1`, `fd00:64:<zone>::1`), persisted in `/mnt/data3/kant-pastebin/berths.json`; hands `BERTH_ADDR`/`BERTH_URL` to children. |
| `tools/theseus-root.sh` | Overlayfs chroot manager (`status\|mount\|umount\|sweep`) over `/` + `/mnt/data*`, with a writable upper layer as the only state. |
| `assets/door-client.js` | Browser client for `/door/api` + `door.wasm` (`door_alloc`/`door_render` ABI). |
| `crates/ipfs-core` | Shared zero-dependency Rust core for Kant invite/room/chat protocol; compiles natively and to `wasm32-unknown-unknown` (`assets/ipfs-core.wasm`). |
| `src/bin/ipfs-public.rs` | Native Rust port of the `ipfs-public` gateway + Kant relay + browser chat server (`serve` / `relay` / CLI subcommands). |
| `assets/chat.html`, `assets/chat.js` | Browser chat client that computes witness/room/invite/line encode+parse in the shared WASM core. |
| `assets/selfhost.html`, `assets/selfhost.js`, `crates/zos-repo-manager/src/repo_manager.rs` | Unified self-hosted board: code browser, git log/offline bundle, WASM chat, issues, comments, and likes. State persists in `localStorage`, shares via a URL fragment, and syncs through the relay when reachable. Served at Worker/Rust `/selfhost` and published as the Pages `index.html`. When served by the native binary, the **Repos** tab lists repositories under `--repos-dir`, fetches remotes, reports repo/.git sizes, scans and prunes ignored large files matching glob patterns, manages branches/stashes, and adds/removes/prunes worktrees. |
| `crates/zos-ipfs-public` | ZOS FFI cdylib plugin exposing the shared core (`zos_plugin_*` ABI). |
| `crates/kant-share` | Reusable native Rust helper for plugins: creates a private Kant room, encrypts data as `KZC1`, publishes ciphertext to IPFS, and posts a `KZPUB1` key share. Reuses `ipfs-core`; used by `zos-disk-usage`. |
| `crates/zos-disk-usage` | Rust disk-usage tile/reports over Postgres `zos_inodes`: native ZOS FFI plugin/ELF, Worker wasm server, static client, and native `share`/`join`/`read`/`fetch`/`invite` private-chat data shares. |
| `crates/zos-repo-manager`, `deploy/zos-repo-manager.manifest.json`, `pipelight.toml`, `.github/workflows/repo-manager.yml`, `assets/repo-manager.html` | Publishable Nora crate and ZOS FFI plugin for the repository manager (`libzos_repo_manager.so`; operations `list`, `fetch`, `branches`, `stash`, `scan`, `prune`, `worktrees`), sharing `repo_manager.rs` with the native board. Pipelight pipelines `repo-manager` / `repo-manager-publish` test, build, package, and build the landing page; the GitHub Action packages/publishes the Nora crate and deploys the landing page to Cloudflare Pages, while the main workflow also serves it at Worker `/repo-manager` and includes the plugin in the artifact registry. |
| `crates/zos-nora`, `deploy/zos-nora.manifest.json` | ZOS FFI cdylib plugin for the Nora cargo registry (`libzos_nora.so`; operations `health`, `index`, `package`, `publish`, `release`, `config`, `about`, `status`, `tile`). Packs and publishes crates, checks sparse-index versions, and keeps tokens out of responses. |
| `crates/zos-pipelight`, `deploy/zos-pipelight.manifest.json`, `pipelight.toml`, `docs/NORA_PIPELIGHT.md` | ZOS FFI cdylib plugin for Pipelight pipelines (`libzos_pipelight.so`; operations `pipelines`, `list`, `show`, `validate`, `run`, `config`, `about`, `status`, `tile`). Parses `pipelight.toml` and runs pipelines/steps with dry-run and per-command results. |
| `crates/zos-bootstrap`, `deploy/zos-bootstrap.manifest.json`, `docs/ZOS_BOOTSTRAP.md` | Recursive ZOS bootstrap target: C-ABI plugin (`libzos_bootstrap.so`; operations `bootstrap`, `inspect`, `config`, `about`, `status`, `tile`) plus the `zos-bootstrap` spore executable. `bootstrap` copies the spore to `<target>/bin/zos-bootstrap`, writes `bootstrap.sh`, launches it, and each zoospore recursively copies and launches itself into nested child targets until `max_depth` (capped at 8 depth, 8 branching, 256 total spores). |
| `crates/zos-diagonalize`, `deploy/zos-diagonalize.manifest.json`, `docs/ZOS_DIAGONALIZE.md` | ZOS FFI cdylib plugin (`libzos_diagonalize.so`; operations `goals`, `enrich`, `diagonalize`, `reconstruct`, `inspect`, `config`, `about`, `status`, `tile`) that treats an old tree/git revision as a template, aligns it diagonally against new local/GitHub code, enriches goals from old and new docs, reconstructs `<out_dir>/tree/` from the best matching parts with a per-file `report.json`, and ranks associated/affine/similar/vector objects via a SPARQL-style cost planner. |
| `crates/zos-pgvector`, `deploy/zos-pgvector.manifest.json`, `docs/ZOS_PGVECTOR.md` | ZOS FFI cdylib plugin for Postgres + pgvector (`libzos_pgvector.so`; operations `health`, `init`, `embed`, `upsert`, `search`, `plan`, `estimate`, `introspect`, `refresh`, `realtime`, `config`, `about`, `status`, `tile`). Embeds objects deterministically, stores/searches vectors with pgvector cosine distance, exposes Postgres `EXPLAIN (FORMAT JSON)` costs for enrich ranking, estimates plugin data depth and scan speed in 8 KiB pages into the `zos_plugin_tables` catalog for the PostgreSQL planner, mounts local roots (`~/tools`, `~/git`, `/mnt/data1/forgejo/repos`) and disk parquet datasets into the same planner catalog, ingests plocate and chroot inode data into queryable `zos_plocate_paths`, `zos_inodes`, and `zos_chroot_<name>` tables/views, and introspects/refreshes all ZOS registry and host-loaded plugins into pgvector with realtime polling. |
| `crates/zos-plantuml`, `deploy/zos-plantuml.manifest.json`, `docs/ZOS_PLANTUML.md` | ZOS FFI cdylib plugin for PlantUML rendering on two Rust engines: `plantuml-core` 0.6.1 (default) and `plantuml-little` 1.2026.2-4 (`libzos_plantuml.so`; operations `render`, `render_blocks`, `blocks`, `config`, `about`, `status`, `tile`). Renders C4, sequence, component and class diagrams to SVG with the bundled stdlib and no Java. Used by the `gui2proof-pipeline` tile; the old Java script is archived under `reference/java-plantuml/` for reference and compliance. Docs also list 27 onboarded Rust PlantUML GitHub repos; headless demos for them are in `demos/plantuml-repos/` (18 demos ok, 7 skipped, 0 failed; see `docs/PLANTUML_REPO_DEMOS.md`). |
| `docs/NORA_WASM_DISTRIBUTION.md`, `tools/dedupe-nora-crates.py`, `tools/build-zos-wasm.sh`, `tools/nora-wasm-tile.py`, `deploy/nora-wasm.tile.mount.json` | Plan and scaffolding for deduping the Nora cargo registry (`1,977` extra crate versions), building the ZOS plugins to `wasm32-unknown-unknown`, exposing them as WASM ZOS plugins, and controlling the work through freebuff2 tiles and vendormod. Dedupe is dry-run by default and moves (never deletes) extra versions into a dated backup. |
| `tools/package-pipeline-worker.sh`, `tools/package-pipeline-tile.py`, `deploy/package-pipeline.tile.mount.json`, `/mnt/data3/kant/tile-plan-nora`, `/mnt/data3/kant/tile-plan-flow` | Per-package pipeline status for the freebuff2 ZOS crates: git, native build, nix build, wasm build, nora build, ipfs export, github publishing. Worker updates `/tmp/package-pipeline-status.json` and both plan services per point; surfaced in harbor-web as `package-pipeline`, `nora-wasm-plan` and `package-flow-plan` tiles. |
| `docs/PACKAGE_FLOW_GIT_TO_IPFS.md`, plan paste `20261223_175404_package_flow_git_to_ipfs_hosting` | Plan for the flow of packages from git to IPFS hosting: stages, IPFS hosting detail (kant-ipfs add, Worker asset install, manifest update, wrangler deploy, verify), constant processing, safety. Plan service on port 8125. |
| `tools/paste-tile.py`, `tools/publish-paste-tile.py`, `docs/PASTE_TILE_PUBLISH.md`, `docs/ISO_PGVECTOR_REPORT.md` | Render a Kant paste as a self-contained tile and stage/publish it to Cloudflare Worker, GitHub Pages, and Docker Hub (OCI layout + Dockerfile); includes live tile mount installation and paste metadata. |
| `deploy/freebuff2-relay.service`, `deploy/ipfs-public-tile.mount.json`, `deploy/zos-ipfs-public.manifest.json` | Relay systemd unit, `kant-tile/1` tile mount for `/tile/ipfs-public`, and zos plugin manifest. |
| `.github/workflows/cloudflare.yml`, `cloudflare/`, `tools/stage-cloudflare.sh`, `tools/build-artifact-registry.py`, `tools/build-deployment-report.py`, `tools/build-pages-site.py` | GitHub Actions workflow that builds Rust/WASM + native relay + zos plugin, runs the native server tests (including the self-hosted board and relay-sync tests), stages them with git/Nix/chat-room registry metadata, generates `/report` and the static self-hosted board, and deploys the Cloudflare Worker gateway, Durable Object relay, WASM chat UI, `/selfhost`, `/aggregator`, and the public deployment report when `CLOUDFLARE_API_TOKEN` / `CLOUDFLARE_ACCOUNT_ID` repository secrets are configured; optional repository variable `CLOUDFLARE_WORKER_NAME` overrides the default Worker name `ipfs-public` and `ARTIFACT_GATEWAY_URL` overrides the public base URL. The report and Pages mirror are uploaded as `freebuff2-deployment-report` and `freebuff2-pages-site` artifacts. GitHub Actions also deploys the Pages mirror to GitHub Pages; an optional `CLOUDFLARE_PAGES_API_TOKEN` secret with Pages Edit permission deploys it to Cloudflare Pages (`CLOUDFLARE_PAGES_ACCOUNT_ID` / `CLOUDFLARE_PAGES_PROJECT` override the account/project). |
| `docs/DEPLOYMENTS.md` | Measured inventory of the IPFS, Cloudflare Worker/Pages, and Nora deployments this source is published to. |
| `docs/SERVERS.md` | Server inventory and the scale-out checklist for adding more servers. |
| `docs/OFFICIAL_GUIDE.md` | Official end-to-end guide: boot the Nix ISO, deploy the Cloudflare site, publish public and private packages, and share in public and private static or live rooms with optional relay pools and plugins. |
| `docs/DEPLOY_IPFS_GATEWAY_CF.md` | Friend-ready guide and self-contained bundle for deploying the `ipfs-public` Worker on another Cloudflare account, plus the Rust/WASM core, native relay/chat server, zos plugin, and tile-server instructions; published URLs are in `publish/ipfs-gw-cf-deploy.json`. |
| `tools/publish-public.sh` | Packages the repo, adds it to the local IPFS node, publishes it to the public `ipfs-public` Cloudflare Worker, and pushes the crate to Nora. |
| `nix/bootstrap.nix` | Nix expression for the clean chroot bootstrap rootfs: static busybox/bash, TinyCC + make seed toolchain, and offline GNU Mes/TinyCC/GNU sources. |
| `tools/publish-bootstrap.sh` | Builds the Nix bootstrap bundle, tests it in a chroot, age-encrypts and splits it, and publishes the encrypted chunks + manifest to IPFS/Cloudflare. |
| `tools/publish-bootstrap-packages.sh` | Publishes every bootstrap source package and seed binary closure as its own age-encrypted IPFS/Worker object plus a partner package index manifest. |
| `tools/publish-iso.sh` | Builds the bootable Nix live ISO (`mode=iso`), verifies its ISO contents and El Torito record, age-encrypts it, and publishes the encrypted chunks + manifest. |
| `docs/BOOTSTRAP.md` | How the bootstrap bundle and individual packages are built, tested via chroot, encrypted, published, shared with partners, and reassembled. |
| `docs/THREE_PHASE_BOOTSTRAP.md`, `tools/bootstrap-three-phase.sh`, `tools/test-iso-chroot-rebuild.sh`, `tools/in-distro-build.sh` | Three-phase bootstrap: (1) Nix build on the host, (2) rebuild the flake inside a chroot on top of the ISO using only distro tools (Nix, Rust/Cargo, wasm-ld, C toolchain, ELF + wasm outputs), (3) publish to IPFS/Nora and rebuild from the published source. Manage the phases with `zos bootstrap status\|doctor\|phase1\|phase2\|phase3\|all` (or the shell script). |
| `docs/ISO.md` | Layout, boot/use instructions, limits, and encrypted publish flow for the first distribution ISO. |
| `Cargo.toml` | Minimal crate manifest (`freebuff2`) so the source is installable from the Nora cargo registry. |

## Use it directly

- Source on GitHub: <https://github.com/jmikedupont2/freebuff2>
- Self-hosted board (static code/git/chat/issues/comments/likes): <https://jmikedupont2.github.io/freebuff2/> (GitHub Pages) and <https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/selfhost> (Worker)
- Artifacts / aggregator / report (kant account): <https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/aggregator>,
  <https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/artifacts.json>, and
  <https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/report> — native
  `ipfs-public`, `ipfs-core.wasm`, `zos-ipfs-public`, chat client, git archive/bundle,
  per-artifact Nix expressions, and a deterministic chat room per artifact plus a
  central aggregator room.
- IPFS copy: see `publish/artifacts-latest.json` for published artifact CIDs and
  `publish/latest.json` for the source tarball CID; gateway files are served at
  `https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/ipfs/<cid>`.
- Nora packages: `cargo add freebuff2 --registry nora` and
  `cargo add zos-repo-manager --registry nora` (index
  `sparse+https://solana.solfunmeme.com/nora/cargo/index/`).
- Repo manager landing page: <https://freebuff2-repo-manager.pages.dev/> (Cloudflare Pages)
  and Worker `/repo-manager` on the public gateway.

### Local repository manager

The Pages/Worker board is static, so repository mutations are provided only by
the native server:

```bash
cargo build --release --bin ipfs-public
target/release/ipfs-public serve --assets-dir cloudflare/assets --repos-dir ~/projects
# open http://127.0.0.1:8788/selfhost and choose the Repos tab
```

`--repos-dir` is repeatable; without it the server uses the current directory
(and its parent when run inside a repository). `--worktrees-dir` overrides where
new worktrees are created (default: `freebuff2-worktrees` beside the repo/search
dir). The Repos tab can:

- list repositories, branches, remotes, dirty paths, stashes and worktrees, with
  working-tree and `.git` sizes;
- run `git fetch --all --prune`, create/switch/delete local branches, and stash,
  pop, apply or drop dirty changes (including **Stash + switch**);
- scan untracked/ignored files with glob patterns (`*`, `?`, `**`; a pattern
  without `/` matches a basename) and a minimum size, then prune only matching
  ignored files after confirmation — tracked files are never deleted;
- add worktrees on an existing or new branch under `--worktrees-dir`, remove
  clean worktrees, and prune stale worktree metadata.

`/api/repos/*` is available only in `serve` mode and rejects cross-origin
mutations; keep the default `127.0.0.1` bind unless you really need remote access.

### Repo manager plugin, package, and page

The same repository-manager core is also a ZOS plugin and Nora crate:

```bash
cargo build --release --locked --manifest-path crates/zos-repo-manager/Cargo.toml
zos invoke zos-repo-manager list '{"repos_dirs":["/path/to/projects"]}'
./tools/publish-repo-manager.sh            # build .crate + publish/zos-repo-manager-latest.json
./tools/publish-repo-manager.sh --publish  # publish to Nora if not indexed
pipelight run repo-manager                 # test, build, package, build page
./tools/build-repo-manager-site.sh         # publish/work/repo-manager-pages-site
```

See `docs/REPO_MANAGER.md` for plugin inputs and deployment details. The GitHub
Action `.github/workflows/repo-manager.yml` builds/tests both crates, packages
the Nora crate, optionally publishes with `NORA_TOKEN`, and deploys the landing
page to Cloudflare Pages (`CLOUDFLARE_REPO_MANAGER_PAGES_PROJECT`, default
`freebuff2-repo-manager`).

### Nora and Pipelight ZOS plugins

The Nora registry and Pipelight pipeline code are also Rust C-ABI ZOS plugins:

```bash
cargo build --release --locked --manifest-path crates/zos-nora/Cargo.toml
cargo build --release --locked --manifest-path crates/zos-pipelight/Cargo.toml
zos invoke zos-nora health '{}'
zos invoke zos-nora index '{"name":"zos-repo-manager","version":"0.1.0"}'
zos invoke zos-pipelight pipelines '{}'
zos invoke zos-pipelight run '{"pipeline":"repo-manager","dry_run":true}'
```

See `docs/NORA_PIPELIGHT.md` for inputs and operation details. Both plugins
are tested/built by `pipelight.toml`, the Cloudflare workflow, and the artifact
registry (`/nix/zos-nora.nix`, `/nix/zos-pipelight.nix`).

### Recursive zoospore bootstrap target

`zos-bootstrap` is both a plugin and a spore executable that copies itself to a
new target and repeats there recursively:

```bash
cargo build --release --locked --manifest-path crates/zos-bootstrap/Cargo.toml
crates/zos-bootstrap/target/release/zos-bootstrap bootstrap \
  --target /tmp/zos-spore --max-depth 2 --branching 1
crates/zos-bootstrap/target/release/zos-bootstrap inspect --target /tmp/zos-spore
zos invoke zos-bootstrap bootstrap '{"target":"/tmp/zos-spore","max_depth":2,"branching":1}'
zos invoke zos-bootstrap inspect '{"target":"/tmp/zos-spore"}'
```

Each target contains `bin/zos-bootstrap`, `bootstrap.sh`, and `spore.json`;
children live in `zoospore-<depth>-<index>/`. See `docs/ZOS_BOOTSTRAP.md`.

### Diagonalize an old template into new GitHub code

`zos-diagonalize` uses the old version as DNA: old docs and new GitHub docs
enrich the project goals, and every old file is aligned against one or more new
sources to select the best parts. The template's unmatched lines survive;
aligned lines are replaced by the highest-scoring source (`mosaic`), or whole
files can be replaced (`file`). Nothing is written into the old tree.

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
  "sources": ["/path/to/new-code", "owner/repo"],
  "out_dir": "publish/work/diagonalize"
}'
zos invoke zos-diagonalize inspect '{"out_dir":"publish/work/diagonalize"}'
```

Output: `tree/`, `report.json` (goals, candidate scores, selected source, and
changed/inserted/kept lines per file), and `GOALS.enriched.md`. See
`docs/ZOS_DIAGONALIZE.md`.

### Enrich objects and pgvector search

`zos-diagonalize enrich` finds associated objects, affine (mean-centered
vector) matches, lexical similar objects, and vector neighbors, then ranks them
with a SPARQL-style cost planner (`scan`/`join`/`orderBy`). `zos-pgvector`
provides the Postgres/pgvector side: deterministic embeddings, schema setup,
upserts, cosine vector search, and `EXPLAIN (FORMAT JSON)` planner costs.
`pgvector` search results can be passed as `pgvector_matches` and planner
costs as `postgres_plan`; the enrich planner uses the Postgres unit cost to
calibrate vector scoring.

```bash
cargo build --release --locked --manifest-path crates/zos-pgvector/Cargo.toml
zos invoke zos-pgvector health '{}'
zos invoke zos-pgvector init '{}'
zos invoke zos-pgvector upsert '{"objects":[{"id":"repo:src/lib.rs","path":"src/lib.rs","content":"..."}]}'
zos invoke zos-pgvector search '{"query":"affine vector search","limit":10}'
zos invoke zos-pgvector plan '{"query":"affine vector search","limit":10}'
zos invoke zos-pgvector introspect '{}'
zos invoke zos-pgvector refresh '{}'
zos invoke zos-pgvector realtime '{"polls":10,"interval_ms":2000}'
zos invoke zos-diagonalize enrich '{
  "template": "/path/to/old", "source": "/path/to/new",
  "query": "affine vector search", "limit": 10,
  "pgvector_matches": [],
  "postgres_plan": {"total_cost": 12.5, "plan_rows": 10, "node_type": "Seq Scan"}
}'
```

`introspect` merges `zos list --json` (registry) and `zos plugin list --json`
(host-loaded plugins) into `zos-plugin:<name>` pgvector objects; `refresh`
diffs fingerprints and loads only new/changed plugins, and `realtime` polls that
path repeatedly to pick up new plugins. See `docs/ZOS_PGVECTOR.md` and
`docs/ZOS_DIAGONALIZE.md` for inputs and planner algebra details.

## Publishing

```bash
# after committing the change you want to publish
tools/publish-public.sh
```

The script is idempotent: adding the same bytes to IPFS returns the same CID,
and a Nora version that is already indexed is left in place.

On every push to `main`, the Cloudflare workflow builds the binaries and runs
`tools/stage-cloudflare.sh`, which publishes them to the kant Worker at
`/ipfs/<cid>` with Nix files at `/nix/<name>.nix`, Git links pinned to the
commit, per-artifact chat rooms, the central `/aggregator` page, and the public
deployment report at `/report` (also uploaded as the
`freebuff2-deployment-report` GitHub Actions artifact). The workflow also
deploys the same static site to GitHub Pages and stages the self-hosted board at
Worker `/selfhost`. Locally:

```bash
tools/build-wasm.sh
cargo build --release --bin ipfs-public
cargo build --release --manifest-path crates/zos-ipfs-public/Cargo.toml
tools/stage-cloudflare.sh          # also adds staged bytes to local IPFS if 127.0.0.1:8094 is up
tools/seed-artifact-rooms.sh
```

### Paste reports as publishable tiles

A paste can be rendered as a live tile and packaged for Cloudflare, GitHub
Pages, and Docker Hub:

```bash
tools/publish-paste-tile.py --post --file docs/ISO_PGVECTOR_REPORT.md \
  --name iso-pgvector-report --targets cloudflare,github,dockerhub \
  --install-local-tile --live-paste
# external publish (wrangler deploy, GitHub commit, skopeo push):
tools/publish-paste-tile.py --paste <id> --name <slug> --publish
```

The live local tile is `/tile/<slug>`; staged outputs live under
`publish/paste-tiles/<slug>/` and `cloudflare/assets/paste-tiles/<slug>/`.
See `docs/PASTE_TILE_PUBLISH.md` for target details and credentials.

## Status

Scratch/fragment stage. `src/berths.rs` notes it is temporary until `portd` /
`harbourmaster` take over. No build configuration beyond the crate manifest
needed for registry publishing.
