# gui2proof pipeline — Rust PlantUML plugin update

Date: 2026-12-23.

The `gui2proof-pipeline` tile no longer uses Java. It renders every PlantUML
block of the design post with the new Rust zos plugin `zos-plantuml`.

## What changed

- New zos FFI plugin: `crates/zos-plantuml` (`libzos_plantuml.so`, manifest
  `deploy/zos-plantuml.manifest.json`).
- Operations: `render`, `render_blocks`, `blocks`, `config`, `about`, `status`,
  `tile`.
- Engines:
  - `core` (default): `plantuml-core` 0.6.1. Renders 4 of 4 C4 design blocks.
  - `little`: `plantuml-little` 1.2026.2-4. Renders 4 of 4 C4 design blocks.
- The tile loads the plugin through the zos C ABI and caches SVGs by source
  hash. No Java, no jar.
- The old Java tile script is saved at
  `reference/java-plantuml/gui2proof-pipeline-tile-java.py` for reference and
  compliance only. The jar is not copied into the repo.
- Tests: `cargo test --locked` on `zos-plantuml` passes 7 tests. `zos verify
  zos-plantuml` shows no disagreement. The tile returns HTTP 200 with 4 SVGs.

## Engines tested against the 4 design blocks

| Crate | Result |
|---|---|
| `plantuml-core` 0.6.1 | 4 of 4 (default engine) |
| `plantuml-little` 1.2026.2-4 | 4 of 4 (alternate engine) |
| `puml` 0.3.0 | 3 of 4 (block 3 fails: mixed component + deployment) |
| `pumlsvg` 0.1.0 | 0 of 4 (no C4/component support) |

## Onboarded GitHub repos

27 Rust PlantUML and diagram repos were onboarded with
`~/tools/onboard-recent-repos.sh` (24 onboarded, 3 reused, 0 failed).
Mirrors live at `~/git/github.com/<owner>/<repo>.git`; worktrees live under
`/mnt/data1/time-2026/12-december/23/<repo>`.

Full list and notes: `docs/ZOS_PLANTUML.md` in `freebuff2`.
