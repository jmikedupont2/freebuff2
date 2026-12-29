# zos-nora

ZOS FFI cdylib plugin for the Nora cargo registry workflow. It exposes the
Nora operations through the standard `zos_plugin_*` C ABI, so they can be
invoked directly without shelling out to `tools/publish-repo-manager.sh`.

## Operations

| Operation | Input | Result |
|---|---|---|
| `health` | `{}` | Nora `/health` status and JSON |
| `index` | `{"name":"zos-repo-manager","version":"0.1.0"}` | Sparse index lookup, versions, and `indexed` flag |
| `package` | `{}` or `{"manifest":"crates/zos-nora/Cargo.toml"}` | Runs `cargo package`, copies the `.crate` to `out_dir`, writes `<name>-latest.json` |
| `publish` | `{}` or `{"force":true}` | Publishes to Nora when the version is not already indexed |
| `release` | `{}` | `package` followed by `publish` |
| `config` / `about` / `status` / `tile` | `{}` | Metadata and effective non-secret config |

Config JSON accepts `root`, `manifest` (default
`crates/zos-repo-manager/Cargo.toml`), `out_dir` (default `publish`),
`nora_url`, `nora_public_url`, `nora_index`, `cargo`, and `token` /
`nora_token` (exported to Cargo as `CARGO_REGISTRIES_NORA_TOKEN`, never
returned in responses). Per-call input can override the same fields.

## Build

```bash
cargo build --release --locked --manifest-path crates/zos-nora/Cargo.toml
cargo test --locked --manifest-path crates/zos-nora/Cargo.toml
```

Artifact: `crates/zos-nora/target/release/libzos_nora.so`
Manifest: `deploy/zos-nora.manifest.json`

## Invoke examples

```bash
zos invoke zos-nora health '{}'
zos invoke zos-nora index '{"name":"zos-repo-manager","version":"0.1.0"}'
zos invoke zos-nora package '{"root":"/path/to/freebuff2"}'
zos invoke zos-nora release '{"root":"/path/to/freebuff2","token":"..."}'
```
