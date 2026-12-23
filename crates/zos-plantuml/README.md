# zos-plantuml

ZOS FFI cdylib plugin for PlantUML rendering on the Rust `plantuml-core` engine.
No Java, no JVM, no Graphviz process, no network. C4 diagrams render through the
bundled PlantUML stdlib.

## Operations

| Operation | Input | Result |
|---|---|---|
| `render` | `{"source":"@startuml ..."}` or `{"source_path":"file.puml"}` | SVG for one diagram |
| `render_blocks` | `{"markdown":"..."}` or `{"markdown_path":"design.md"}` | SVG for every ```plantuml / ```puml block |
| `blocks` | `{"markdown":"..."}` or `{"markdown_path":"design.md"}` | PlantUML block titles and sources |
| `config` / `about` / `status` / `tile` | `{}` | Engine and plugin metadata |

The engine is `plantuml-core` 0.6.1. Inline input is capped at 1 MiB.

## Build

```bash
cargo build --release --locked --manifest-path crates/zos-plantuml/Cargo.toml
cargo test --locked --manifest-path crates/zos-plantuml/Cargo.toml
```

Artifact: `crates/zos-plantuml/target/release/libzos_plantuml.so`
Manifest: `deploy/zos-plantuml.manifest.json`

## Invoke examples

```bash
zos invoke zos-plantuml about '{}'
zos invoke zos-plantuml render '{"source":"@startuml\nAlice -> Bob: hi\n@enduml"}'
zos invoke zos-plantuml blocks '{"markdown_path":"publish/gui2proof-pipeline/design.md"}'
zos invoke zos-plantuml render_blocks '{"markdown_path":"publish/gui2proof-pipeline/design.md"}'
```

## Use in tiles

`tools/gui2proof-pipeline-tile.py` calls this plugin for each PlantUML block in
the design paste. It keeps no Java path. The old Java tile script is archived at
`reference/java-plantuml/` for reference and compliance only.
