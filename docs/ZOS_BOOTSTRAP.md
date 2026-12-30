# Recursive zoospore bootstrap target (`zos-bootstrap`)

This document covers the `zos-bootstrap` plugin and zoospore spore executable
(recursive target copy). For the three-phase self-hosting bootstrap of
freebuff2 (host Nix build, ISO chroot rebuild, publish and rebuild), use
`zos bootstrap` and see `docs/THREE_PHASE_BOOTSTRAP.md`.

`crates/zos-bootstrap` is both a ZOS C-ABI plugin and a launchable spore
executable:

| Artifact | Path |
|---|---|
| Plugin (`zos_plugin_*` ABI) | `crates/zos-bootstrap/target/release/libzos_bootstrap.so` |
| Spore executable | `crates/zos-bootstrap/target/release/zos-bootstrap` |
| Manifest | `deploy/zos-bootstrap.manifest.json` |

## Flow

`zos-bootstrap bootstrap` launches a fresh zoospore at `target`:

1. Copy the `zos-bootstrap` spore executable to `<target>/bin/zos-bootstrap`.
2. Write `<target>/bootstrap.sh`, which re-executes the copied spore with the
   same depth/branching settings.
3. Run the copied spore. It writes `<target>/spore.json` with status `running`.
4. If `recursive` is true and `depth < max_depth`, each spore creates
   `branching` child targets named `zoospore-<depth+1>-<index>`, copies its own
   executable into each child's `bin/zos-bootstrap`, and launches the copy.
5. Each child repeats the same self-bootstrap recursively. Completed spores
   update `spore.json` to `status: "bootstrapped"` and list their direct
   children.

With defaults (`max_depth = 2`, `branching = 1`) the result is three spores:
the root at depth 0, one child at depth 1, and one grandchild at depth 2.
`max_depth = 0` or `recursive = false` bootstraps only the requested target.

## Target layout

```
<target>/
  bin/zos-bootstrap     copied spore executable
  bootstrap.sh          re-runnable launcher for this spore
  spore.json            pid, depth, limits, status, direct children
  zoospore-1-0/         child spore target (when recursive)
    bin/zos-bootstrap
    bootstrap.sh
    spore.json
    zoospore-2-0/
      ...
```

## Plugin operations

| Operation | Input | Notes |
|---|---|---|
| `bootstrap` | `{"target":"/path/to/target","max_depth":2,"branching":1}` | `target` is required. `wait` defaults to true; set `wait:false` to detach and log to `<target>/spore.log`. |
| `inspect` | `{"target":"/path/to/target"}` | Reads `spore.json` files from the root and each recorded child target. |
| `config` / `about` / `status` / `tile` | `{}` | Effective config and metadata. |

Config/input overrides: `root`, `binary` / `spore_binary`, `max_depth`,
`branching`, `recursive`, `wait`, `name` / `spore_id`.

Spore binary resolution order:

1. Per-call `binary` / `spore_binary`.
2. Config `binary` / `spore_binary`.
3. `ZOS_BOOTSTRAP_BIN`.
4. Current executable when it is the `zos-bootstrap` spore binary.
5. `crates/zos-bootstrap/target/{release,debug}/zos-bootstrap`.
6. `target/{release,debug}/zos-bootstrap`.
7. `zos-bootstrap` on `PATH`.

## Safety limits

- `max_depth` is capped at 8.
- `branching` is capped at 8.
- The planned tree is capped at 256 zoospores; `validate_limits` rejects
  combinations such as `max_depth = 3, branching = 8`.
- `target = "/"` is refused.

## Build and usage

```bash
# three-phase self-hosting bootstrap (zos CLI)
zos bootstrap status
zos bootstrap all

# recursive zoospore target
cargo build --release --locked --manifest-path crates/zos-bootstrap/Cargo.toml
cargo test --locked --manifest-path crates/zos-bootstrap/Cargo.toml

# CLI
crates/zos-bootstrap/target/release/zos-bootstrap self-check
crates/zos-bootstrap/target/release/zos-bootstrap bootstrap \
  --target /tmp/zos-spore --max-depth 2 --branching 2
crates/zos-bootstrap/target/release/zos-bootstrap inspect --target /tmp/zos-spore

# Plugin ABI
zos invoke zos-bootstrap bootstrap \
  '{"root":"/path/to/freebuff2","target":"/tmp/zos-spore","max_depth":2,"branching":1}'
zos invoke zos-bootstrap inspect '{"target":"/tmp/zos-spore"}'
```

`spore.json` example (root spore, waiting for completion):

```json
{
  "plugin": "zos-bootstrap",
  "version": "0.1.0",
  "spore_id": "zoospore-1234",
  "pid": 1234,
  "depth": 0,
  "max_depth": 2,
  "branching": 1,
  "recursive": true,
  "target": "/tmp/zos-spore",
  "binary": "/tmp/zos-spore/bin/zos-bootstrap",
  "bootstrap_script": "/tmp/zos-spore/bootstrap.sh",
  "status": "bootstrapped",
  "children": [
    {
      "spore_id": "zoospore-1234-0",
      "target": "/tmp/zos-spore/zoospore-1-0",
      "state_file": "/tmp/zos-spore/zoospore-1-0/spore.json",
      "pid": 1235,
      "depth": 1,
      "status": "bootstrapped",
      "exit_code": 0
    }
  ]
}
```

## Integration

- `pipelight.toml` tests and builds the plugin and spore target.
- The Cloudflare workflow builds/tests both artifacts and uploads the manifest.
- The artifact registry includes `zos-bootstrap` (`libzos_bootstrap.so`,
  installed as `$out/lib/libzos_bootstrap.so`) and `zos-bootstrap-spore`
  (`zos-bootstrap`, installed as `$out/bin/zos-bootstrap`).
