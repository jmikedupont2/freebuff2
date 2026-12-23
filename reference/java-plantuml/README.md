# Archived Java PlantUML tile (reference and compliance only)

This folder keeps the previous Java PlantUML path for reference and compliance.
Nothing here runs in the tile or in the `zos-plantuml` plugin.

## What is here

| File | What it was |
|---|---|
| `gui2proof-pipeline-tile-java.py` | The first `gui2proof-pipeline` tile script. It rendered each ```plantuml block with a local PlantUML jar through `java -jar ... -tsvg -pipe`. |

## What was used

- Renderer: local PlantUML jar at
  `/mnt/data1/nix/time/2024/04/21/plantuml-icon-font-sprites/src/assets/bin/plantuml.jar`,
  run with OpenJDK 21 from the Nix store.
- Limits found with that jar: `!theme plain` caused a syntax error; block-form
  `skinparam` lines could fail with "No @startuml found"; remote `!include`
  failed; C4 stdlib was not available.

## Why it is archived

The current path is `tools/gui2proof-pipeline-tile.py` plus the Rust
`zos-plantuml` plugin (`crates/zos-plantuml`). That path uses the MIT-licensed
`plantuml-core` crate and needs no Java, JVM, or jar.

## Compliance notes

- The PlantUML jar is not copied into this repository. Only the old script text
  is kept here.
- The jar and the Java runtime keep their own upstream licenses. Check them
  before any redistribution of a bundle that contains the jar.
- The replacement engine, `plantuml-core` 0.6.1, is MIT licensed. Its C4 stdlib
  comes from C4-PlantUML (MIT).
- Keep this folder unchanged if a license or provenance review needs the old
  rendering path.
