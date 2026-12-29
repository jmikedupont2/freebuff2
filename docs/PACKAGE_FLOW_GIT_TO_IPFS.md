# Package flow: git to IPFS hosting

This document plans the end-to-end flow of a freebuff2 ZOS package from its
git source to hosting on the `ipfs-public` Cloudflare Worker. It is the plan
behind the `package-flow-plan` tile (plan service on port 8125, paste
`20261223_175404_package_flow_git_to_ipfs_hosting`) and the
`package-pipeline` tile (per-crate status).

## Stages

Each package (crate under `crates/zos-*`) passes through these stages, in
order. The worker (`tools/package-pipeline-worker.sh`) processes one crate per
run and records per-stage status in `/tmp/package-pipeline-status.json` and in
the plan service state.

1. **git** — source is tracked and committed in the freebuff2 repository.
   Verified by `git ls-files crates/<crate>`.
2. **native build** — `cargo build --release` produces
   `crates/<crate>/target/release/lib<crate>.so`. Verified by the .so existing.
3. **nix build** — a Nix artifact exists at `nix/artifacts/<crate>.nix`.
   (Currently missing for all crates; to be added.)
4. **wasm build** — `cargo build --target wasm32-unknown-unknown` produces
   `assets/<crate>.wasm`. Verified by the .wasm existing. `zos-pgvector` is
   currently blocked on host-only `Metadata::ctime`/`dev`.
5. **nora build** — the Nora cargo registry is healthy and the crate is
   publishable (`cargo publish --registry nora`). Verified by Nora health.
6. **ipfs export** — the package bytes are added to kant-ipfs, the CID is
   recorded, the bytes are installed into the `ipfs-public` Worker assets
   (`assets/files/<cid>`), `assets/manifest.json` and `public.tsv` are updated,
   the Worker is redeployed with `wrangler deploy`, and the bytes are verified
   by fetching them back through the Worker gateway and comparing SHA-256.
   (Currently the worker only checks that `cloudflare/assets/files` exists;
   the real export steps are run by `tools/publish-public.sh`.)
7. **github publishing** — the crate source is committed and pushed; GitHub
   Actions build and deploy the Worker and Pages site.
   Verified by `git log --oneline -1 -- crates/<crate>`.

## IPFS hosting detail (stage 6)

The `ipfs-public` Worker is a manifest-backed static IPFS gateway. To host a
package:

1. `curl -X POST --data-binary @file http://127.0.0.1:8094/api/ipfs/add`
   returns a CID.
2. Copy the bytes to `assets/files/<cid>` (both in the repo's `cloudflare/`
   tree and in `IPFS_PUBLIC_ROOT/cf`).
3. Update `assets/manifest.json` with `{cid: {bytes, sha256, type}}`.
4. Append a row to `public.tsv`.
5. `wrangler deploy --config wrangler.toml` (with SOPS Cloudflare credentials).
6. Verify: `curl $WORKER/ipfs/<cid>` and compare SHA-256 to the local file.

The helper for the whole repo is `tools/publish-public.sh` (ipfs + nora
stages). Per-package, the same steps apply to the `.crate` fetched from Nora
and to each WASM artifact.

## Constant processing

- `pipelight run package-pipeline` runs the pipeline.
- `tools/package-pipeline-worker.sh` processes one crate per invocation
  (round-robin by oldest `updated_at`), so repeated runs advance all crates.
- `deploy/systemd/package-pipeline-worker.timer` runs the worker every 5
  minutes (template; enable after review).
- The `package-pipeline` tile auto-refreshes every 30 seconds.
- The plan service (port 8125) shows per-point status and offers schedule/
  surface/start actions.

## Safety

- No registry data is deleted by this flow.
- Tiles are read-only; apply steps require explicit flags and credentials.
- IPFS publishing requires SOPS credentials and a Cloudflare account.

## Status

| Stage | State |
|---|---|
| git | tracked per crate |
| native build | done for all 8 crates |
| nix build | missing (to be added) |
| wasm build | done for 7 of 8 (zos-pgvector blocked) |
| nora build | Nora healthy |
| ipfs export | worker checks only; real export via publish-public.sh |
| github publishing | committed; push pending |