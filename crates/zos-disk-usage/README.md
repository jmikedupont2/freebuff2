# zos-disk-usage

Rust replacement for `tools/disk-usage-tile.py` and `tools/disk-usage-reports.py`.
One source builds:

- `libzos_disk_usage.so` — native ZOS FFI cdylib plugin (`zos_plugin_*` ABI).
- `zos-disk-usage` — native ELF binary for `kant-tile/1` exec requests, snapshots, and Markdown reports.
- `zos_disk_usage.wasm` — `wasm32-unknown-unknown` module for the Cloudflare Worker (server-side render) and the Cloudflare static client (browser render).

The tile reads Postgres tables `zos_inodes`, `zos_chroots`, `zos_plocate_paths`, and `zos_plugin_tables` through `psql` on native. The wasm module has no Postgres access: it renders a JSON data snapshot produced by the native binary.

## Native

```bash
cargo build --release --locked --features cli --manifest-path crates/zos-disk-usage/Cargo.toml
echo '{"mount":"disk-usage","query":{"tab":"projects","q":"chroot-ci"}}' \
  | crates/zos-disk-usage/target/release/zos-disk-usage
crates/zos-disk-usage/target/release/zos-disk-usage snapshot --out assets/disk-usage-data.json
crates/zos-disk-usage/target/release/zos-disk-usage reports /tmp/disk-usage-reports
```

Plugin operations: `status`, `about`, `tile`, `config`, `data`, `render`, `response`, `reports`,
plus native-only `share`, `join`, `read`, `fetch`, and `invite`.

```bash
zos invoke zos-disk-usage data '{"fresh":true}'
zos invoke zos-disk-usage response '{"query":{"tab":"projects"}}'
```

## Private chat share

`share` captures the current disk-usage JSON snapshot (or `data` from the input),
seals it as KZC1 with XChaCha20-Poly1305 and a fresh file key, publishes only
the ciphertext as a raw CIDv1 in the IPFS Worker assets, creates a fresh private
Kant room, and posts one `KZPUB1 <json>` key-share line. It returns the invite
link for the browser loader (`https://<worker>/loader#<kzinvite>`), where the
recipient can chat and decrypt the disk data in the browser. The room secret
stays in the invite fragment and in the local state file (mode 0600).

```bash
# native CLI: dry-run first (no network or deploy)
crates/zos-disk-usage/target/release/zos-disk-usage share --dry-run \
  --state /tmp/disk-usage-chat.json --as alice

# live share: public Postgres snapshot by default; state defaults to
# ~/.config/zos/disk-usage-chat.json (or ZOS_DISK_USAGE_CHAT)
crates/zos-disk-usage/target/release/zos-disk-usage share --fresh --as alice --out /tmp/share.json

# recipient side (or use the loader link in a browser)
crates/zos-disk-usage/target/release/zos-disk-usage join '<invite-link>' --state /tmp/friend.json --as bob
crates/zos-disk-usage/target/release/zos-disk-usage read --state /tmp/friend.json
crates/zos-disk-usage/target/release/zos-disk-usage fetch --state /tmp/friend.json --out /tmp/disk.json
crates/zos-disk-usage/target/release/zos-disk-usage invite --state /tmp/friend.json
```

Plugin calls use the same JSON fields:

```bash
zos invoke zos-disk-usage share '{"fresh":true,"dry_run":true,"state":"/tmp/du-chat.json","peer":"alice"}'
zos invoke zos-disk-usage join '{"state":"/tmp/friend.json","invite":"<link>"}'
zos invoke zos-disk-usage read '{"state":"/tmp/friend.json"}'
zos invoke zos-disk-usage fetch '{"state":"/tmp/friend.json","include_data":true}'
```

The share code lives in `crates/kant-share` so other plugins can reuse the same
capture/encrypt/publish/room logic. Defaults target the existing `ipfs-public`
Worker and loader; override with `ZOS_SHARE_RELAY`, `ZOS_SHARE_LOADER`,
`IPFS_PUBLIC_ROOT`, `IPFS_PUBLIC_BASE`, `KANT_SOPS_REGISTRY`, or `IPFS_URL`.
Use `deploy: false` (CLI `--no-deploy`) to stage the ciphertext without running
`wrangler deploy`; use `ipfs_url` to also add it to the local `kant-ipfs` node.

## Wasm

```bash
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER=wasm-ld cargo build --release --locked --lib \
  --target wasm32-unknown-unknown --manifest-path crates/zos-disk-usage/Cargo.toml
```

Wasm exports: `disk_usage_alloc`, `disk_usage_free`, `disk_usage_health`,
`disk_usage_render(data, q, tab)`, `disk_usage_response(request, data)`.
`disk_usage_render` returns HTML bytes. `disk_usage_response` returns a
`kant-tile/1` response JSON object.

Cloudflare Worker: `cloudflare/worker.js` instantiates `/disk-usage.wasm` and
renders `/tile/disk-usage` from `/disk-usage-data.json`.
Cloudflare static: `assets/disk-usage.html` + `assets/disk-usage.js` load
`/disk-usage.wasm` in the browser and render the same page from the snapshot.
