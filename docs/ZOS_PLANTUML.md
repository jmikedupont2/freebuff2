# ZOS PlantUML plugin (Rust, no Java)

`zos-plantuml` is a ZOS FFI cdylib plugin that renders PlantUML to SVG with
Rust engines. It replaces the Java PlantUML jar in the `gui2proof-pipeline`
tile.

| Item | Value |
|---|---|
| Crate | `crates/zos-plantuml` |
| Artifact | `crates/zos-plantuml/target/release/libzos_plantuml.so` |
| Manifest | `deploy/zos-plantuml.manifest.json` |
| Default engine | `plantuml-core` 0.6.1 (MIT) |
| Alternate engine | `plantuml-little` 1.2026.2-4 |
| Java required | no |
| Format | SVG |
| C4 support | bundled PlantUML stdlib |

## Engines

Pass `"engine": "core"` (default) or `"engine": "little"` in the input. Both
render all 4 blocks of `publish/gui2proof-pipeline/design.md` to SVG.

| Engine key | Crate | Version | C4 design blocks | Notes |
|---|---|---|---|---|
| `core` (default) | `plantuml-core` | 0.6.1 | 4 of 4 | MIT, small, wasm-compatible core, no JVM or Graphviz process |
| `little` | `plantuml-little` | 1.2026.2-4 | 4 of 4 | Byte-parity goal with Java PlantUML v1.2026.2, 29 diagram types, prebuilt Graphviz layout library |
| not integrated | `puml` (alliecatowo/puml) | 0.3.0 | 3 of 4 | Block 3 (component + deployment) fails with `E_FAMILY_MIXED` |
| not integrated | `pumlsvg` (balx/pumlsvg) | 0.1.0 | 0 of 4 | No C4/component support; rejects `skinparam` keys used by the design |

`plantuml-little` needs the `metrics-ttf-parser` feature. The plugin enables it
with default features off.

## Operations

| Operation | Input | Result |
|---|---|---|
| `render` | `{"source"}` or `{"source_path"}` / `{"path"}`, optional `"engine"` | `{ok, engine, engine_version, format, bytes, svg}` |
| `render_blocks` | `{"markdown"}` or `{"markdown_path"}` / `{"path"}`, optional `"engine"` | `{ok, engine, engine_version, count, rendered, failed, diagrams:[{index,title,svg|error}]}` |
| `blocks` | `{"markdown"}` or `{"markdown_path"}` / `{"path"}` | `{ok, count, blocks:[{index,title,bytes,src}]}` |
| `config`, `about`, `status`, `tile` | `{}` | Plugin and engine metadata |

Notes:

- `render_blocks` extracts ```` ```plantuml ```` and ```` ```puml ```` fences.
- A failed diagram does not stop the other diagrams. `failed` counts errors and
  `ok` is `true` only when all blocks render.
- Inline input is capped at 1 MiB.
- Every render response reports `java_required: false`.
- An unknown `engine` value returns an error and lists `core, little`.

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
zos invoke zos-plantuml config '{}'
zos invoke zos-plantuml render '{"source":"@startuml\nAlice -> Bob: hi\n@enduml"}'
zos invoke zos-plantuml render '{"source":"@startuml\nAlice -> Bob: hi\n@enduml","engine":"little"}'
zos invoke zos-plantuml blocks '{"markdown_path":"publish/gui2proof-pipeline/design.md"}'
zos invoke zos-plantuml render_blocks '{"markdown_path":"publish/gui2proof-pipeline/design.md","engine":"little"}'
```

## Tile integration

`tools/gui2proof-pipeline-tile.py` reads the design paste, splits it into text
and PlantUML blocks, and loads the `zos-plantuml` FFI plugin through the zos C
ABI (`zos_plugin_init` / `zos_plugin_invoke`) for each block. SVGs are cached by
SHA-256 of the source in `/tmp/gui2proof-pipeline-tile-cache-<uid>`. The tile
script has no Java or jar code.

## Reference and compliance

The old Java tile script is saved at
`reference/java-plantuml/gui2proof-pipeline-tile-java.py` for reference and
compliance only. It is not used by the tile or the plugin. See
`reference/java-plantuml/README.md` for the jar path, limits, and license
notes. The Java jar is not copied into this repository.

## Onboarded Rust PlantUML GitHub repos

On 2026-12-23, 27 GitHub repos were onboarded with:

```bash
~/tools/onboard-recent-repos.sh <owner/repo> ...
```

Result: 24 onboarded, 3 reused, 0 failed. The script writes a mirror under
`~/git/github.com/<owner>/<repo>.git` and a dated worktree under
`/mnt/data1/time-2026/12-december/23/<repo>` (or reuses an existing worktree).

| Repo | Role | Worktree |
|---|---|---|
| `bjornharrtell/plantuml-rs` | Rust renderer, source of default engine `plantuml-core` | `/mnt/data1/time-2026/12-december/23/plantuml-rs` |
| `kookyleo/plantuml-little` | Rust renderer, source of alternate engine `plantuml-little` | `/mnt/data1/time-2026/12-december/23/plantuml-little` |
| `Actrium/supramark` | New home of `crates/plantuml-little` | `/mnt/data1/time-2026/12-december/23/supramark` |
| `alliecatowo/puml` | Rust renderer, tested 3/4 | reused `/mnt/data1/time-2026/09-september/15/puml` |
| `grahambrooks/puml` | Rust renderer, tested 3/4 (`puml` crate) | reused `/mnt/data1/time-2026/09-september/15/puml` |
| `kauffinger/puml` | Rust renderer | reused `/mnt/data1/time-2026/09-september/15/puml` |
| `balx/pumlsvg` | Rust sequence/class/state renderer, tested 0/4 C4 | `/mnt/data1/time-2026/12-december/23/pumlsvg` |
| `askidmobile/PlantUML_RUST` | Rust PlantUML project | `/mnt/data1/time-2026/12-december/23/PlantUML_RUST` |
| `h3ll5ur7er/rockuml` | Rust PlantUML-compatible renderer | `/mnt/data1/time-2026/12-december/23/rockuml` |
| `HenrikNilsson/puml-rs-renderer` | Pure-Rust PlantUML to SVG renderer | `/mnt/data1/time-2026/12-december/23/puml-rs-renderer` |
| `daleione/typstuml` | PlantUML-compatible engine for Typst | `/mnt/data1/time-2026/12-december/23/typstuml` |
| `b0x207/typst-plantuml` | PlantUML renderer for Typst | `/mnt/data1/time-2026/12-december/23/typst-plantuml` |
| `Helms-AI/structurizr-rs` | C4/Structurizr in Rust | `/mnt/data1/time-2026/12-december/23/structurizr-rs` |
| `HiroyukiFuruno/katana-render-plantuml` | PlantUML renderer for KatanA | `/mnt/data1/time-2026/12-december/23/katana-render-plantuml` |
| `EKGF/owl-uml-class-diagram` | OWL/RDF UML class diagrams to SVG | `/mnt/data1/time-2026/12-december/23/owl-uml-class-diagram` |
| `sangvisperri-bit/tuml` | Terminal UML renderer | `/mnt/data1/time-2026/12-december/23/tuml` |
| `Julien-cpsn/PlanTUI` | Terminal PlantUML editor and renderer | `/mnt/data1/time-2026/12-december/23/PlanTUI` |
| `cocalon/rsdoc` | Embed PlantUML in Rust doc comments | `/mnt/data1/time-2026/12-december/23/rsdoc` |
| `sytsereitsma/mdbook-plantuml` | mdBook renderer preprocessor | `/mnt/data1/time-2026/12-december/23/mdbook-plantuml` |
| `hamaluik/mdbook-puml` | mdBook renderer preprocessor | `/mnt/data1/time-2026/12-december/23/mdbook-puml` |
| `likeahuman-ai/humanuml` | PlantUML activity subset to SVG | `/mnt/data1/time-2026/12-december/23/humanuml` |
| `mrorigo/plantuml-state-diagram-parser` | PlantUML state parser | `/mnt/data1/time-2026/12-december/23/plantuml-state-diagram-parser` |
| `looter3/puml-parser` | PlantUML parser | `/mnt/data1/time-2026/12-december/23/puml-parser` |
| `trevershick/puml-lsp` | PlantUML language server | `/mnt/data1/time-2026/12-december/23/puml-lsp` |
| `dolezvo1/nihonium` | Rust diagramming/CASE editor | `/mnt/data1/time-2026/12-december/23/nihonium` |
| `enhapu-afk/omaspec` | Native PlantUML/Mermaid editor | `/mnt/data1/time-2026/12-december/23/omaspec` |
| `losnah-think/mumu` | WebAssembly/MCP diagram tool | `/mnt/data1/time-2026/12-december/23/mumu` |

Note: the three `puml` repos resolved to the same existing worktree
`/mnt/data1/time-2026/09-september/15/puml` because the onboarding script reuses
a worktree by repo name. Their separate mirrors exist under
`~/git/github.com/<owner>/puml.git`.

## Repo demos

Headless demos for all 27 onboarded repos live in `demos/plantuml-repos/` and
run with `python3 demos/plantuml-repos/run-demos.py`. Measured result: 18 demos
ok (20 repos), 7 skipped with a recorded reason, 0 failed. The per-repo demo
commands, artifacts and skip reasons are in `docs/PLANTUML_REPO_DEMOS.md`.
