# PlantUML repo demos

Headless demos for the 27 onboarded Rust PlantUML repositories (see
`docs/ZOS_PLANTUML.md` for the repo list and worktree paths).

| Path | What it is |
|---|---|
| `demo-sequence.puml`, `demo-class.puml` | Shared sample inputs used by the renderers |
| `bin/plantuml` | `plantuml` CLI shim that calls `zos invoke zos-plantuml render` (no Java) |
| `run-demos.py` | Builds and runs each demo, collects artifacts, writes `REPORT.md` and `results.json` |

## Run

```bash
# builds with cargo (uses the current cargo config), then runs every demo
python3 demos/plantuml-repos/run-demos.py

# run only selected demos, or reuse binaries already built
python3 demos/plantuml-repos/run-demos.py --only humanuml tuml
python3 demos/plantuml-repos/run-demos.py --no-build
```

Outputs go to `publish/work/plantuml-repo-demos/<demo>/` (gitignored), with
`REPORT.md` and `results.json` at the top level. The measured report is also
summarized in `docs/PLANTUML_REPO_DEMOS.md`.

Environment overrides:

| Variable | Default | Use |
|---|---|---|
| `PLANTUML_REPO_ROOT` | `/mnt/data1/time-2026/12-december/23` | Root of the dated worktrees |
| `PLANTUML_PUML_WORKTREE` | `/mnt/data1/time-2026/09-september/15/puml` | Shared `puml` worktree for the three `puml` repos |
| `PLANTUML_DEMO_TARGET_ROOT` | `<worktree>/target` | Per-repo `CARGO_TARGET_DIR` root |
| `PLANTUML_DEMO_OUT` | `publish/work/plantuml-repo-demos` | Output directory |

## Notes

- The `plantuml` shim accepts `-tsvg`, `-pipe`, `-output DIR`, `--format` and
  `-version`. `mdbook-plantuml`, `typst-plantuml` and `PlanTUI` find it on
  `PATH` through the runner (`WRAP_BIN`), so no Java jar is needed.
- `mdbook-plantuml` receives the mdBook 0.5 preprocessor input: a JSON array
  `[context, book]`. The runner writes it to `mdbook-input.json`.
- `puml-rs-renderer` is a library, so the runner builds a small consumer crate
  under `out/crate/` with a path dependency on the worktree.
- Skipped demos record the exact blocker in the report. They do not fail the
  run.
