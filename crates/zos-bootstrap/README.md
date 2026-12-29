# zos-bootstrap

Recursive ZOS bootstrap target. This crate builds:

- `libzos_bootstrap.so` — standard `zos_plugin_*` C-ABI cdylib plugin.
- `zos-bootstrap` — the spore executable launched at the target and recursively
  copied/launched into nested child targets.

## How a bootstrap works

1. The plugin's `bootstrap` operation resolves the `zos-bootstrap` spore binary.
2. It creates `<target>/bin/zos-bootstrap`, copies the spore there, writes a
   re-runnable `<target>/bootstrap.sh`, and starts the copied spore.
3. The spore writes `<target>/spore.json` and, while `depth < max_depth`, for
   each index in `0..branching`:
   - creates `<target>/zoospore-<next-depth>-<index>/`,
   - copies its own executable to `<child>/bin/zos-bootstrap`,
   - launches that copy to bootstrap itself there recursively.
4. Every target ends up with `bin/zos-bootstrap`, `bootstrap.sh`, and
   `spore.json`; `inspect` walks the tree and summarizes all spores.

Limits: `max_depth <= 8`, `branching <= 8`, and the total planned tree is
capped at 256 zoospores. Defaults are `max_depth = 2`, `branching = 1`
(three spores: root, child, grandchild), `recursive = true`, `wait = true`.

## Operations

| Operation | Input | Result |
|---|---|---|
| `bootstrap` | `{"target":"/tmp/spore","max_depth":2,"branching":1}` | Copies and launches a new zoospore at `target`; waits unless `wait:false` |
| `inspect` | `{"target":"/tmp/spore"}` | Walks `spore.json` files and returns the spore tree summary |
| `config` / `about` / `status` / `tile` | `{}` | Metadata and effective config |

Config/input fields: `root`, `target`, `binary` / `spore_binary`, `max_depth`,
`branching`, `recursive`, `wait`, `name` / `spore_id`.

If `binary` is omitted, the plugin searches `ZOS_BOOTSTRAP_BIN`,
`crates/zos-bootstrap/target/{release,debug}/zos-bootstrap`,
`target/{release,debug}/zos-bootstrap`, `zos-bootstrap` on `PATH`, and the
current executable when it names the spore binary.

## Build

```bash
cargo build --release --locked --manifest-path crates/zos-bootstrap/Cargo.toml
cargo test --locked --manifest-path crates/zos-bootstrap/Cargo.toml
```

Artifacts:

- `crates/zos-bootstrap/target/release/libzos_bootstrap.so`
- `crates/zos-bootstrap/target/release/zos-bootstrap`

Manifest: `deploy/zos-bootstrap.manifest.json`  
Guide: `docs/ZOS_BOOTSTRAP.md`

## Examples

```bash
# Direct recursive spore launch (7 spores: max_depth 2, branching 2)
crates/zos-bootstrap/target/release/zos-bootstrap bootstrap \
  --target /tmp/zos-spore --max-depth 2 --branching 2

crates/zos-bootstrap/target/release/zos-bootstrap inspect --target /tmp/zos-spore

# Through the ZOS plugin ABI
zos invoke zos-bootstrap bootstrap \
  '{"target":"/tmp/zos-spore","max_depth":2,"branching":1}'
zos invoke zos-bootstrap inspect '{"target":"/tmp/zos-spore"}'

# Re-run a spore from inside its target
/tmp/zos-spore/bootstrap.sh
```

Target layout for `branching = 2`, `max_depth = 2`:

```
/tmp/zos-spore/
  bin/zos-bootstrap
  bootstrap.sh
  spore.json
  zoospore-1-0/
    bin/zos-bootstrap
    bootstrap.sh
    spore.json
    zoospore-2-0/
      bin/zos-bootstrap
      bootstrap.sh
      spore.json
    zoospore-2-1/
      ...
  zoospore-1-1/
    ...
```
