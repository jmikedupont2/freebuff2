# ZOS PlantUML plugin (Rust, no Java)

`zos-plantuml` is a ZOS FFI cdylib plugin that renders PlantUML to SVG with the
Rust `plantuml-core` crate. It replaces the Java PlantUML jar in the
`gui2proof-pipeline` tile.

| Item | Value |
|---|---|
| Crate | `crates/zos-plantuml` |
| Artifact | `crates/zos-plantuml/target/release/libzos_plantuml.so` |
| Manifest | `deploy/zos-plantuml.manifest.json` |
| Engine | `plantuml-core` 0.6.1 (MIT) |
| Java required | no |
| Format | SVG |
| C4 support | bundled PlantUML stdlib |

## Why `plantuml-core`

Two Rust crates were tested against the 4 C4/PlantUML blocks in
`publish/gui2proof-pipeline/design.md`:

| Crate | Result |
|---|---|
| `puml` 0.3.0 | 3 of 4 blocks. Block 3 (components + deployment elements) fails with `E_FAMILY_MIXED`. |
| `plantuml-core` 0.6.1 | 4 of 4 blocks. No errors. |

`plantuml-core` also has the C4 stdlib bundled, is wasm-compatible, and has no
JVM or Graphviz process. The plugin uses it.

## Operations

| Operation | Input | Result |
|---|---|---|
| `render` | `{"source"}` or `{"source_path"}` / `{"path"}` | `{ok, engine, format, bytes, svg}` |
| `render_blocks` | `{"markdown"}` or `{"markdown_path"}` / `{"path"}` | `{ok, count, rendered, failed, diagrams:[{index,title,svg|error}]}` |
| `blocks` | `{"markdown"}` or `{"markdown_path"}` / `{"path"}` | `{ok, count, blocks:[{index,title,bytes,src}]}` |
| `config`, `about`, `status`, `tile` | `{}` | Plugin and engine metadata |

Notes:

- `render_blocks` extracts ```` ```plantuml ```` and ```` ```puml ```` fences.
- A failed diagram does not stop the other diagrams. `failed` counts errors and
  `ok` is `true` only when all blocks render.
- Inline input is capped at 1 MiB.
- The plugin reports `java_required: false` in every render response.

## Build and test

```bash
cargo test --locked --manifest-path crates/zos-plantuml/Cargo.toml
cargo build --release --locked --manifest-path crates/zos-plantuml/Cargo.toml
```

`pipelight run repo-manager` runs the same test and build commands.

## Register and invoke

The plugin is registered in `~/zos-server/plugins/zos-plugin-registry.json` and
linked from `~/zos-server/plugins/zos-plantuml/`.

```bash
zos verify zos-plantuml
zos invoke zos-plantuml about '{}'
zos invoke zos-plantuml render '{"source":"@startuml\nAlice -> Bob: hi\n@enduml"}'
zos invoke zos-plantuml blocks '{"markdown_path":"publish/gui2proof-pipeline/design.md"}'
zos invoke zos-plantuml render_blocks '{"markdown_path":"publish/gui2proof-pipeline/design.md"}'
```

## Tile integration

`tools/gui2proof-pipeline-tile.py` reads the design paste, splits it into text
and PlantUML blocks, and calls `zos invoke zos-plantuml render` for each block.
SVGs are cached by SHA-256 of the source in
`/tmp/gui2proof-pipeline-tile-cache-<uid>`. The tile script no longer searches
for Java or a jar file.

## Reference and compliance

The old Java tile script is saved at
`reference/java-plantuml/gui2proof-pipeline-tile-java.py` for reference and
compliance only. It is not used by the tile or the plugin. See
`reference/java-plantuml/README.md` for the jar path, the engine history, and
the license notes. The Java jar is not copied into this repository.
