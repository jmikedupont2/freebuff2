# Nora WASM distribution plan

This document plans the full distribution work requested for the Nora registry
and the freebuff2 ZOS plugins: dedupe the registry, compile the libraries to
WebAssembly, expose them as WASM ZOS plugins, and add freebuff2 tiles to
control and view the work. The pipeline runs semi-automatically through
`vendormod` (the collected Rust module scanner and its systemd timer).

## Goal

- Update the running Nora cargo registry (`http://127.0.0.1:4000`,
  storage `/mnt/data1/nora/storage`).
- Remove duplicate crate versions from that storage, keeping one version per
  crate name.
- Compile the resulting libraries to `wasm32-unknown-unknown`.
- Make those libraries available as ZOS plugins that run in WebAssembly.
- Add freebuff2 tiles (`deploy/*.tile.mount.json` + `tools/*-tile.py`) to
  control and view the work.
- Drive the work in small batches through `vendormod` (controller on
  `127.0.0.1:8890`, timer `vendormod-batch.timer`).

## Current state (measured 2026-12-23)

- Nora registry storage: `1,704` crate directories, `676` of them hold more
  than one version, `1,977` extra versions in total.
- Vendormod index: `30,461` crate roots from `/mnt/data1/nix/index/allrs.txt`.
- freebuff2 ZOS plugins: 8 crates under `crates/zos-*`, all `cdylib` + `rlib`,
  each depending on `serde_json` (and `plantuml-*` for `zos-plantuml`).
- Only `crates/ipfs-core` currently builds to `wasm32-unknown-unknown`
  (`assets/ipfs-core.wasm`).

## Step 1 - Dedupe the Nora registry (safe, reversible)

Tool: `tools/dedupe-nora-crates.py`.

1. Run the dry run first:
   `python3 tools/dedupe-nora-crates.py`
2. Review `/tmp/nora-dedupe-report.json`. It lists every crate with more than
   one version, the version kept (newest by semver), and the versions to move.
3. Apply only after review:
   `python3 tools/dedupe-nora-crates.py --apply`
   Extra versions move into a dated backup directory
   `/mnt/data1/nora/storage/.dedupe-backup-<timestamp>/`. Nothing is deleted,
   so a bad call can be reverted by moving the folders back.
4. Restart or let the Nora service pick up the new storage layout. Verify with
   `curl http://127.0.0.1:4000/health`.

The script refuses to apply without write access to the storage root, so run it
as the `nora` user or with `sudo` for the apply step.

## Step 2 - Build the ZOS plugins to WebAssembly

Tool: `tools/build-zos-wasm.sh`.

1. Run `tools/build-zos-wasm.sh`. It builds every `crates/zos-*` crate for
   `wasm32-unknown-unknown` and writes the result to
   `/tmp/zos-wasm-build-report.json`.
2. Successful builds are copied to `assets/zos-<name>.wasm`.
3. Crates that use `std::process` or `std::fs` (bootstrap, diagonalize,
   nora, pgvector, pipelight, repo-manager) will not be useful in wasm as they
   are. For those, split the pure logic into a wasm-safe core crate (like
   `crates/ipfs-core`) and keep the host-only operations in the native cdylib.
   `zos-plantuml` and `zos-ipfs-public` are the first candidates because their
   cores are already described as wasm-compatible.

## Step 3 - Expose the libraries as WASM ZOS plugins

1. Add a `wasm` plugin type to the ZOS manifest schema and to `zos-cli`
   (currently only `ffi` cdylib plugins are loaded through `libloading`).
   A wasm plugin needs a small runtime (wasmtime or wasmer) in `zos-cli`, or
   a browser-side loader using the existing `assets/*.wasm` pattern.
2. Each wasm plugin manifest points at `assets/zos-<name>.wasm` and lists its
   operations. The `tile` operation stays the same so the pastebin driver can
   mount it.
3. Publish the wasm artifacts to Nora/IPFS through the existing
   `zos-nora` / `publish-public.sh` path so other hosts can fetch them.

## Step 4 - freebuff2 tiles for control and view

Tool: `tools/nora-wasm-tile.py`, mount: `deploy/nora-wasm.tile.mount.json`.

1. The tile reports Nora dedupe counts, WASM build results, and vendormod
   progress. It is read-only and changes no registry data.
2. Add more tiles as the pipeline grows:
   - one tile per ZOS plugin showing build status and wasm size;
   - one tile to trigger a dedupe dry run or a wasm rebuild through the
     vendormod controller.

## Step 5 - Semi-automation through vendormod

1. Use `zos vendormod index` to rebuild the crate root index when the
   collected `.rs` list changes.
2. Use `zos vendormod scan` and the batch timer to push crate metadata into
   IPLD shmem (`@ipld_car_shmem_data3_repos`).
3. Add a new vendormod stage that runs `tools/dedupe-nora-crates.py` (dry run
   only by default) and `tools/build-zos-wasm.sh`, recording results in shmem
   so the tiles can show them.
4. Control the pace through the existing controller at `127.0.0.1:8890`
   (pause, resume, batch size, interval, run now, reset).

## Safety and rollback

- Dedupe never deletes: extra versions move to a dated backup directory.
- WASM builds do not touch the registry.
- Tiles are read-only.
- All apply steps require explicit flags (`--apply`) and write access.

## Scheduling

- Pipelight pipeline: `pipelight run nora-wasm` (defined in `pipelight.toml`).
  Steps: dedupe dry run, wasm build, tile view.
- Optional daily timer: `deploy/systemd/nora-wasm-build.timer` and
  `deploy/systemd/nora-wasm-build.service`. These files are templates; enable
  them only after review (`systemctl --user enable --now nora-wasm-build.timer`).
- The build script skips crates whose wasm asset is already fresh, so repeated
  runs stay cheap.

## Status

| Item | State |
|---|---|
| Dedupe tool (dry run) | implemented: `tools/dedupe-nora-crates.py` |
| Dedupe apply | implemented behind `--apply` |
| WASM build script | implemented: `tools/build-zos-wasm.sh` (7 of 8 crates build; zos-pgvector fails on host-only `Metadata::ctime`/`dev`) |
| Status tile | implemented: `tools/nora-wasm-tile.py` |
| Tile mount | implemented: `deploy/nora-wasm.tile.mount.json` |
| ZOS wasm plugin type | planned |
| Semi-automated vendormod stage | planned |

LIVE TILE MOUNT DOCUMENT
------------------------
The JSON below is the kant-tile/1 mount document embedded in this paste;
the pastebin renders it live above this text and keeps the report as source text.

{
  "protocol": "kant-tile/1",
  "name": "nora-wasm",
  "title": "Nora registry dedupe + WASM ZOS plugins",
  "version": "0.1.0",
  "description": "Read-only status for the Nora cargo registry dedupe plan and WASM builds of freebuff2 ZOS plugins.",
  "provider": {
    "kind": "exec",
    "command": [
      "/usr/bin/python3",
      "/home/mdupont/projects/freebuff2/tools/paste-tile.py",
      "--title",
      "Nora registry dedupe + WASM ZOS plugins",
      "--paste",
      "20261223_214236_nora_registry_dedupe_wasm_zos_plugins_heopapgfewnt"
    ],
    "timeout_ms": 15000
  },
  "tags": [
    "nora",
    "wasm",
    "zos",
    "plugin",
    "dedupe",
    "vendormod",
    "tile"
  ],
  "source": "paste:20261223_214236_nora_registry_dedupe_wasm_zos_plugins_heopapgfewnt"
}