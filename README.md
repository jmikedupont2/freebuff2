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
| `crates/zos-ipfs-public` | ZOS FFI cdylib plugin exposing the shared core (`zos_plugin_*` ABI). |
| `deploy/freebuff2-relay.service`, `deploy/ipfs-public-tile.mount.json`, `deploy/zos-ipfs-public.manifest.json` | Relay systemd unit, `kant-tile/1` tile mount for `/tile/ipfs-public`, and zos plugin manifest. |
| `.github/workflows/cloudflare.yml`, `cloudflare/`, `tools/stage-cloudflare.sh` | GitHub Actions workflow that builds Rust/WASM + native relay + zos plugin and deploys the Cloudflare Worker gateway, Durable Object relay, and WASM chat UI when `CLOUDFLARE_API_TOKEN` / `CLOUDFLARE_ACCOUNT_ID` repository secrets are configured; optional repository variable `CLOUDFLARE_WORKER_NAME` overrides the default Worker name `ipfs-public`. |
| `docs/DEPLOYMENTS.md` | Measured inventory of the IPFS, Cloudflare Worker/Pages, and Nora deployments this source is published to. |
| `docs/SERVERS.md` | Server inventory and the scale-out checklist for adding more servers. |
| `docs/DEPLOY_IPFS_GATEWAY_CF.md` | Friend-ready guide and self-contained bundle for deploying the `ipfs-public` Worker on another Cloudflare account, plus the Rust/WASM core, native relay/chat server, zos plugin, and tile-server instructions; published URLs are in `publish/ipfs-gw-cf-deploy.json`. |
| `tools/publish-public.sh` | Packages the repo, adds it to the local IPFS node, publishes it to the public `ipfs-public` Cloudflare Worker, and pushes the crate to Nora. |
| `nix/bootstrap.nix` | Nix expression for the clean chroot bootstrap rootfs: static busybox/bash, TinyCC + make seed toolchain, and offline GNU Mes/TinyCC/GNU sources. |
| `tools/publish-bootstrap.sh` | Builds the Nix bootstrap bundle, tests it in a chroot, age-encrypts and splits it, and publishes the encrypted chunks + manifest to IPFS/Cloudflare. |
| `tools/publish-bootstrap-packages.sh` | Publishes every bootstrap source package and seed binary closure as its own age-encrypted IPFS/Worker object plus a partner package index manifest. |
| `tools/publish-iso.sh` | Builds the bootable Nix live ISO (`mode=iso`), verifies its ISO contents and El Torito record, age-encrypts it, and publishes the encrypted chunks + manifest. |
| `docs/BOOTSTRAP.md` | How the bootstrap bundle and individual packages are built, tested via chroot, encrypted, published, shared with partners, and reassembled. |
| `docs/ISO.md` | Layout, boot/use instructions, limits, and encrypted publish flow for the first distribution ISO. |
| `Cargo.toml` | Minimal crate manifest (`freebuff2`) so the source is installable from the Nora cargo registry. |

## Use it directly

- Source on GitHub: <https://github.com/jmikedupont2/freebuff2>
- IPFS copy: see `publish/latest.json` for the source tarball CID and
  `https://ipfs-public.jmikedupont2.workers.dev/ipfs/<cid>`.
- Nora package: `cargo add freebuff2 --registry nora` (index
  `sparse+https://solana.solfunmeme.com/nora/cargo/index/`).

## Publishing

```bash
# after committing the change you want to publish
tools/publish-public.sh
```

The script is idempotent: adding the same bytes to IPFS returns the same CID,
and a Nora version that is already indexed is left in place.

## Status

Scratch/fragment stage. `src/berths.rs` notes it is temporary until `portd` /
`harbourmaster` take over. No build configuration beyond the crate manifest
needed for registry publishing.
