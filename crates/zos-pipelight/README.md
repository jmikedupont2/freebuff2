# zos-pipelight

ZOS FFI cdylib plugin for Pipelight pipelines. It parses `pipelight.toml` and
exposes the pipelines through the standard `zos_plugin_*` C ABI.

## Operations

| Operation | Input | Result |
|---|---|---|
| `pipelines` / `list` | `{}` | Parsed pipelines, steps, and commands |
| `show` | `{"pipeline":"repo-manager"}` | One pipeline |
| `validate` | `{}` | Pipeline/step/command counts and names |
| `run` | `{"pipeline":"repo-manager"}` | Execute the pipeline; supports `step`, `dry_run`, `continue_on_error`, `cwd`, `shell` |
| `config` / `about` / `status` / `tile` | `{}` | Metadata and effective config |

Config JSON accepts `root` (default cwd), `config_path` (default
`<root>/pipelight.toml`), and `shell` (default `/bin/sh`). Per-call input can
override those fields.

## Build

```bash
cargo build --release --locked --manifest-path crates/zos-pipelight/Cargo.toml
cargo test --locked --manifest-path crates/zos-pipelight/Cargo.toml
```

Artifact: `crates/zos-pipelight/target/release/libzos_pipelight.so`
Manifest: `deploy/zos-pipelight.manifest.json`

## Invoke examples

```bash
zos invoke zos-pipelight pipelines '{}'
zos invoke zos-pipelight validate '{}'
zos invoke zos-pipelight run '{"pipeline":"repo-manager","dry_run":true}'
zos invoke zos-pipelight run '{"pipeline":"repo-manager","step":"test"}'
```
