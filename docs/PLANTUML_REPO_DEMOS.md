# PlantUML repo demos

On 2026-12-23, headless demos were set up for the 27 onboarded Rust PlantUML
GitHub repos. The demo suite is `demos/plantuml-repos/` and the runner is
`demos/plantuml-repos/run-demos.py`.

Measured result: **18 demos ok, 7 skipped, 0 failed** (27 repos covered; the
`puml` demo covers the 3 shared `puml` repos).

Run the suite:

```bash
python3 demos/plantuml-repos/run-demos.py            # build + run all
python3 demos/plantuml-repos/run-demos.py --no-build # reuse built binaries
python3 demos/plantuml-repos/run-demos.py --only humanuml tuml
```

Outputs, `REPORT.md` and `results.json` go to
`publish/work/plantuml-repo-demos/` (gitignored). The demo inputs are
`demo-sequence.puml` and `demo-class.puml` in `demos/plantuml-repos/`.

## Passing demos (18 demos, 20 repos)

| Demo | Repo(s) | What the demo runs | Output artifacts |
|---|---|---|---|
| `humanuml` | `likeahuman-ai/humanuml` | `humanuml render`, `tree`, `check` on `tests/examples/claim-invite.puml` | `claim-invite.svg`, `claim-invite.tree.txt`, `check.txt` |
| `tuml` | `sangvisperri-bit/tuml` | `tuml examples/class.puml --width 60` and `sequence.puml` | `class.txt`, `sequence.txt` |
| `plantuml-rs` | `bjornharrtell/plantuml-rs` | `plantuml-cli` renders the shared sequence and class samples; `--check` | `demo-sequence.svg`, `demo-class.svg`, `check.txt` |
| `pumlsvg` | `balx/pumlsvg` | `pumlsvg -o OUT` on both shared samples | `demo-sequence.svg`, `demo-class.svg` |
| `rockuml` | `h3ll5ur7er/rockuml` | `rockuml --svg -o OUT` on both shared samples | `demo-sequence.svg`, `demo-class.svg` |
| `typstuml` | `daleione/typstuml` | `typstuml examples/class.puml` and `examples/flow.puml` | `examples-class.svg`, `examples-flow.svg` |
| `mumu` | `losnah-think/mumu` | `mumu compile` a formula example, `mumu audit`, `mumu render` | `purchase.flow`, `audit.txt`, `outputs.svg` |
| `structurizr-rs` | `Helms-AI/structurizr-rs` | `structurizr validate`, `render`, `export --format plantuml` on `workspaces/examples/phase1-directives/workspace.dsl` | 3 C4 SVGs, `workspace.puml`, `validate.txt` |
| `owl-uml-class-diagram` | `EKGF/owl-uml-class-diagram` | `cargo test --release --locked -p owl-uml-class-diagram-svg --test golden`; copies the golden SVGs | `knows-adaptive.svg`, `knows-fixed.svg`, `golden-test.txt` |
| `plantuml-state-diagram-parser` | `mrorigo/plantuml-state-diagram-parser` | runs the `blinky` and `game` examples | `blinky.txt`, `game.txt` |
| `puml-rs-renderer` | `HenrikNilsson/puml-rs-renderer` | builds a small consumer crate with a path dependency and renders both shared samples | `demo-sequence.svg`, `demo-class.svg`, `crate/` |
| `puml` | `alliecatowo/puml`, `grahambrooks/puml`, `kauffinger/puml` | `puml` on both shared samples and `examples/sequence.puml` (shared worktree) | `demo-sequence.svg`, `demo-class.svg`, `examples-sequence.svg` |
| `mdbook-plantuml` | `sytsereitsma/mdbook-plantuml` | feeds a mdBook 0.5 preprocessor input with a `plantuml` fence; `plantuml-cmd` is the `zos-plantuml` shim | `book.out.json`, `chapter.svg`, generated cache SVG |
| `PlanTUI` | `Julien-cpsn/PlanTUI` | `plantui examples/bob_alice.pmu render OUT --extension svg` with `PLANT_UML` set to the shim | `render/bob_alice.svg`, `plantui.log` |
| `typst-plantuml` | `b0x207/typst-plantuml` | watches a Typst file with a `plantuml` block; the shim writes the SVG | `assets/test.svg`, `demo.svg`, `watch.log` |
| `omaspec` | `enhapu-afk/omaspec` | `omaspec lint` and `omaspec render` on `examples/ideas.puml` and `launch.puml` | `ideas.svg`, `launch.svg`, `lint.txt` |
| `rsdoc` | `cocalon/rsdoc` | `cargo doc --release --no-deps --example mermaid`; copies the generated page and `mermaid.min.js` | `mermaid-index.html`, `mermaid.min.js`, `doc.log` |
| `PlantUML_RUST` | `askidmobile/PlantUML_RUST` | runs the `sequence_demo` and `component_demo` example binaries | 27 SVG files, 2 logs |

## Skipped demos (7 repos)

| Demo | Repo | Reason (measured on this host) |
|---|---|---|
| `plantuml-little` | `kookyleo/plantuml-little` | CLI link fails: the prebuilt `graphviz-anywhere` library needs GLIBC 2.38 / GLIBCXX 3.4.32; the host has glibc 2.35. The same engine is already in `zos-plantuml` as engine `little` (`plantuml-little` 1.2026.2-4). |
| `puml-lsp` | `trevershick/puml-lsp` | Does not compile with rustc 1.99: locked `lexical-core 0.7.4` fails with type errors. No older toolchain is installed. |
| `mdbook-puml` | `hamaluik/mdbook-puml` | `tendril 0.4.1` (through mdbook 0.4.15) fails to compile with rustc 1.99: E0793 unaligned field reference. |
| `supramark` | `Actrium/supramark` | Build stops in `graphviz-anywhere`: it downloads `graphviz-native-linux-x86_64.tar.gz` from the v0.2.7 GitHub release, which returns 404, and no local copy exists. The web playground also needs Node, which is not installed. |
| `katana-render-plantuml` | `HiroyukiFuruno/katana-render-plantuml` | Needs a JVM and a PlantUML jar; `java` is not installed. |
| `nihonium` | `dolezvo1/nihonium` | Desktop GUI (egui): run `cargo run --release` on a machine with a display. |
| `puml-parser` | `looter3/puml-parser` | Desktop GUI (Tauri): the frontend needs Node and `cargo tauri build`. |

## How the `plantuml` shim works

`demos/plantuml-repos/bin/plantuml` is a Python script that implements the
parts of the PlantUML CLI the onboarded tools use:

- `-version` prints a version banner (mdbook-plantuml probes this first).
- `-tsvg`, `-pipe`, `-nometadata`, `-pipeNoStderr` and `--format svg` read
  PlantUML source from stdin or a file and write SVG bytes.
- `-output DIR` (or `-o DIR`) writes `DIR/<stem>.svg`.
- Rendering goes through `zos invoke zos-plantuml render`, so it uses
  `plantuml-core` inside the Rust FFI plugin and needs no Java or jar.

The runner puts `bin/` first on `PATH`, and sets `PLANT_UML` for PlanTUI.

## Build notes

- The default host cargo config replaces crates.io with the local Nora mirror,
  which lags crates.io (for example `log 0.4.35`, `resvg 0.50.0`,
  `serde_json 1.0.157`). The measured builds used the direct crates.io index via
  `CARGO_HOME=/tmp/cargo-home` (no source replacement) and per-repo
  `CARGO_TARGET_DIR` under `/mnt/data3/kant/plantuml-repo-demo-target/`.
- The stale sparse-index cache entries for `index.crates.io` were moved to
  `/tmp/crates-io-index-cache-bak-20261223` so cargo could refetch them.
- Cargo binaries were built in release mode. `puml-rs-renderer` needs no repo
  build; its demo crate builds offline.
