# Nora and Pipelight ZOS plugins

The Nora registry workflow and the Pipelight pipeline workflow are exposed as
Rust C-ABI ZOS plugins alongside `zos-ipfs-public` and `zos-repo-manager`.

| Plugin | Crate | Artifact | Manifest |
|---|---|---|---|
| Nora | `crates/zos-nora` | `crates/zos-nora/target/release/libzos_nora.so` | `deploy/zos-nora.manifest.json` |
| Pipelight | `crates/zos-pipelight` | `crates/zos-pipelight/target/release/libzos_pipelight.so` | `deploy/zos-pipelight.manifest.json` |

Both export the standard `zos_plugin_name`, `zos_plugin_version`,
`zos_plugin_description`, `zos_plugin_init`, `zos_plugin_destroy`,
`zos_plugin_free_string`, and `zos_plugin_invoke` ABI.

## Build and test

```bash
cargo test --locked --manifest-path crates/zos-nora/Cargo.toml
cargo test --locked --manifest-path crates/zos-pipelight/Cargo.toml
cargo build --release --locked --manifest-path crates/zos-nora/Cargo.toml
cargo build --release --locked --manifest-path crates/zos-pipelight/Cargo.toml
```

## zos-nora

Operations: `status`, `about`, `tile`, `config`, `health`, `index`, `package`,
`publish`, `release`.

```bash
zos invoke zos-nora health '{}'
zos invoke zos-nora index '{"name":"zos-repo-manager","version":"0.1.0"}'
zos invoke zos-nora package '{"root":"/path/to/freebuff2"}'
zos invoke zos-nora publish '{"root":"/path/to/freebuff2","token":"..."}'
zos invoke zos-nora release '{"root":"/path/to/freebuff2"}'
```

Config JSON: `root`, `manifest` (default
`crates/zos-repo-manager/Cargo.toml`), `out_dir` (default `publish`),
`nora_url`, `nora_public_url`, `nora_index`, `cargo`, and `token` /
`nora_token` (passed as `CARGO_REGISTRIES_NORA_TOKEN`, never returned).
`package` runs `cargo package`, copies the `.crate` into `out_dir`, and writes
`<name>-latest.json`; `publish` skips a version already present in the sparse
index unless `force: true`; `release` runs both.

## zos-pipelight

Operations: `status`, `about`, `tile`, `config`, `pipelines`, `list`, `show`,
`validate`, `run`.

```bash
zos invoke zos-pipelight pipelines '{}'
zos invoke zos-pipelight validate '{}'
zos invoke zos-pipelight show '{"pipeline":"repo-manager"}'
zos invoke zos-pipelight run '{"pipeline":"repo-manager","dry_run":true}'
zos invoke zos-pipelight run '{"pipeline":"repo-manager","step":"test"}'
```

Config JSON: `root` (default cwd), `config_path` (default
`<root>/pipelight.toml`), and `shell` (default `/bin/sh`). `run` accepts
`pipeline`/`name`, optional `step`, `dry_run`, `continue_on_error`, `cwd`, and
`shell`; it returns per-step and per-command status, exit code, duration, and
captured stdout/stderr.

## Integration

`pipelight.toml` builds/tests both plugins, both are built and uploaded by the
Cloudflare workflow, and both are included in the artifact registry with Nix
expressions (`/nix/zos-nora.nix`, `/nix/zos-pipelight.nix`).
