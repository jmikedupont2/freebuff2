#!/usr/bin/env python3
"""Run headless demos for the onboarded Rust PlantUML repositories.

Each demo builds (with cargo) and runs the repository's own example or CLI on
the shared sample files, then writes outputs and one report under
`publish/work/plantuml-repo-demos/`.

Environment:
  PLANTUML_REPO_ROOT        worktree root (default /mnt/data1/time-2026/12-december/23)
  PLANTUML_PUML_WORKTREE    shared worktree for the three `puml` repos
                            (default /mnt/data1/time-2026/09-september/15/puml)
  PLANTUML_DEMO_TARGET_ROOT optional root for per-repo CARGO_TARGET_DIR
  PLANTUML_DEMO_OUT         output root (default <freebuff2>/publish/work/plantuml-repo-demos)

Usage:
  python3 demos/plantuml-repos/run-demos.py [--build|--no-build] [--only ID ...]
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

DEMO_DIR = Path(__file__).resolve().parent
FREEBUFF2 = DEMO_DIR.parents[1]
WRAP_BIN = DEMO_DIR / "bin"
SHARED = DEMO_DIR
DEFAULT_REPO_ROOT = Path("/mnt/data1/time-2026/12-december/23")
DEFAULT_PUML_WORKTREE = Path("/mnt/data1/time-2026/09-september/15/puml")
DEFAULT_OUT = FREEBUFF2 / "publish" / "work" / "plantuml-repo-demos"

CHAPTER = {
    "Chapter": {
        "name": "Chapter 1",
        "content": (
            "```plantuml\n"
            "@startuml\n"
            "Alice -> Bob: hello\n"
            "Bob --> Alice: hi\n"
            "@enduml\n"
            "```\n"
        ),
        "number": None,
        "sub_items": [],
        "path": "chapter_1.md",
        "source_path": "chapter_1.md",
        "parent_names": [],
    }
}


def mdbook_input(root):
    """Preprocessor stdin for mdbook-preprocessor 0.5: a [context, book] array."""
    ctx = {
        "root": str(root),
        "config": {
            "book": {
                "authors": [],
                "language": "en",
                "src": "src",
                "title": "PlantUML demo",
            },
            "build": {"build-dir": "book"},
            "output": {"html": {}},
            "preprocessor": {
                "plantuml": {
                    "plantuml-cmd": "plantuml",
                    "piped": True,
                    "use-data-uris": True,
                },
                "puml": {},
            },
        },
        "renderer": "html",
        "mdbook_version": "0.4.40",
    }
    return [ctx, {"items": [CHAPTER]}]


EXTRACT_SVG = r'''
import base64, json, re, sys
book_path, out_path = sys.argv[1], sys.argv[2]
data = json.load(open(book_path))
if isinstance(data, list):
    book = data[1]
    items = book["items"]
elif "book" in data:
    book = data["book"]
    items = book.get("sections") or book.get("items") or []
else:
    book = data
    items = book.get("items") or book.get("sections") or []
item = items[0]["Chapter"] if "Chapter" in items[0] else items[0]
content = item["content"]
m = re.search(r"<svg.*?</svg>", content, re.S)
if m:
    svg = m.group(0)
else:
    m = re.search(r"data:image/svg\+xml;base64,([A-Za-z0-9+/=]+)", content)
    if not m:
        sys.stderr.write("no SVG found in preprocessor output\n")
        sys.exit(1)
    svg = base64.b64decode(m.group(1)).decode("utf-8")
open(out_path, "w").write(svg)
print("extracted SVG:", out_path, len(svg), "bytes")
'''

# puml-rs is a library: build a small consumer crate in the output directory.
PUML_RS_CRATE = r'''
set -eu
mkdir -p "$OUT/crate/src"
cat > "$OUT/crate/Cargo.toml" <<EOF
[package]
name = "puml-rs-demo"
version = "0.1.0"
edition = "2024"

[dependencies]
puml-rs = { path = "$REPO" }
EOF
cat > "$OUT/crate/src/main.rs" <<'EOF'
use puml_rs::{render_to_svg, DiagramTheme};
fn main() {
    let path = std::env::args().nth(1).expect("input path");
    let src = std::fs::read_to_string(&path).unwrap();
    let svg = render_to_svg(&src, &DiagramTheme::default(), None).unwrap();
    print!("{svg}");
}
EOF
(cd "$OUT/crate" && cargo run --release --offline --quiet -- "$SHARED/demo-sequence.puml" > "$OUT/demo-sequence.svg")
(cd "$OUT/crate" && cargo run --release --offline --quiet -- "$SHARED/demo-class.puml" > "$OUT/demo-class.svg")
'''

DEMOS = [
    {
        "id": "humanuml",
        "title": "humanuml: text flow diagrams to SVG",
        "repos": ["likeahuman-ai/humanuml"],
        "build": "cargo build --release --locked",
        "run": [
            '"$BIN/humanuml" render "$REPO/tests/examples/claim-invite.puml" -o "$OUT/claim-invite.svg"',
            '"$BIN/humanuml" tree "$REPO/tests/examples/claim-invite.puml" > "$OUT/claim-invite.tree.txt"',
            '"$BIN/humanuml" check "$REPO"/tests/examples/*.puml > "$OUT/check.txt"',
        ],
    },
    {
        "id": "tuml",
        "title": "tuml: UML diagrams in a terminal viewport",
        "repos": ["sangvisperri-bit/tuml"],
        "build": "cargo build --release --locked",
        "run": [
            '"$BIN/tuml" "$REPO/examples/class.puml" --width 60 > "$OUT/class.txt"',
            '"$BIN/tuml" "$REPO/examples/sequence.puml" --width 60 > "$OUT/sequence.txt"',
        ],
    },
    {
        "id": "plantuml-rs",
        "title": "plantuml-rs: plantuml-cli renders SVG (default zos-plantuml engine)",
        "repos": ["bjornharrtell/plantuml-rs"],
        "build": "cargo build --release --locked -p plantuml-cli",
        "run": [
            '"$BIN/plantuml-cli" "$SHARED/demo-sequence.puml" > "$OUT/demo-sequence.svg"',
            '"$BIN/plantuml-cli" "$SHARED/demo-class.puml" > "$OUT/demo-class.svg"',
            '"$BIN/plantuml-cli" --check "$SHARED"/demo-*.puml > "$OUT/check.txt"',
        ],
    },
    {
        "id": "plantuml-little",
        "title": "plantuml-little: single-binary PlantUML rerenderer",
        "repos": ["kookyleo/plantuml-little"],
        "skip": (
            "The CLI does not link on this host: its prebuilt graphviz-anywhere "
            "library needs GLIBC 2.38 / GLIBCXX 3.4.32, and the host has glibc 2.35. "
            "The same engine is available in `zos-plantuml` with engine `little`."
        ),
    },
    {
        "id": "pumlsvg",
        "title": "pumlsvg: small sequence/class/state renderer",
        "repos": ["balx/pumlsvg"],
        "build": "cargo build --release --locked",
        "run": [
            '"$BIN/pumlsvg" -o "$OUT" "$SHARED/demo-sequence.puml"',
            '"$BIN/pumlsvg" -o "$OUT" "$SHARED/demo-class.puml"',
        ],
    },
    {
        "id": "rockuml",
        "title": "rockuml: PlantUML CLI-compatible Rust renderer",
        "repos": ["h3ll5ur7er/rockuml"],
        "build": "cargo build --release --locked -p rockuml-cli",
        "run": [
            '"$BIN/rockuml" --svg -o "$OUT" "$SHARED/demo-sequence.puml"',
            '"$BIN/rockuml" --svg -o "$OUT" "$SHARED/demo-class.puml"',
        ],
    },
    {
        "id": "typstuml",
        "title": "typstuml: PlantUML/Mermaid to SVG through Typst",
        "repos": ["daleione/typstuml"],
        "build": "cargo build --release",
        "run": [
            '"$BIN/typstuml" "$REPO/examples/class.puml" "$OUT/examples-class.svg"',
            '"$BIN/typstuml" "$REPO/examples/flow.puml" "$OUT/examples-flow.svg"',
        ],
    },
    {
        "id": "mumu",
        "title": "mumu: flow diagrams with audit and SVG render",
        "repos": ["losnah-think/mumu"],
        "build": "cargo build --release --locked",
        "run": [
            '"$BIN/mumu" compile "$REPO/examples/formulas/purchase.mumu" --vars "$REPO/examples/formulas/inputs.json" -o "$OUT/purchase.flow"',
            '"$BIN/mumu" audit "$REPO/examples/advanced/output-ports.json" showcase > "$OUT/audit.txt"',
            '"$BIN/mumu" render "$REPO/examples/advanced/output-ports.json" -o "$OUT/outputs.svg"',
        ],
    },
    {
        "id": "structurizr-rs",
        "title": "structurizr-rs: Structurizr DSL to C4 SVG and PlantUML",
        "repos": ["Helms-AI/structurizr-rs"],
        "build": "cargo build --release --locked",
        "run": [
            '"$BIN/structurizr" validate "$REPO/workspaces/examples/phase1-directives/workspace.dsl" > "$OUT/validate.txt"',
            '"$BIN/structurizr" render --workspace "$REPO/workspaces/examples/phase1-directives/workspace.dsl" --output "$OUT/svg"',
            '"$BIN/structurizr" export --workspace "$REPO/workspaces/examples/phase1-directives/workspace.dsl" --format plantuml --output "$OUT/workspace.puml"',
        ],
    },
    {
        "id": "owl-uml-class-diagram",
        "title": "owl-uml-class-diagram: OWL/RDF neighbourhood to SVG class diagram",
        "repos": ["EKGF/owl-uml-class-diagram"],
        "build": "cargo build --release --locked -p owl-uml-class-diagram-svg --tests",
        "run": [
            'cargo test --release --locked -p owl-uml-class-diagram-svg --test golden > "$OUT/golden-test.txt" 2>&1',
            'cp "$REPO/crates/owl-uml-class-diagram-svg/tests/golden/knows-adaptive.svg" "$OUT/"',
            'cp "$REPO/crates/owl-uml-class-diagram-svg/tests/golden/knows-fixed.svg" "$OUT/"',
        ],
    },
    {
        "id": "plantuml-state-diagram-parser",
        "title": "plantuml-state-diagram-parser: pest parser examples",
        "repos": ["mrorigo/plantuml-state-diagram-parser"],
        "build": "cargo build --release --locked --examples",
        "run": [
            '"$BIN/examples/blinky" > "$OUT/blinky.txt" 2>&1',
            '"$BIN/examples/game" > "$OUT/game.txt" 2>&1',
        ],
    },
    {
        "id": "puml-rs-renderer",
        "title": "puml-rs-renderer: zero-dependency library rendered from a demo crate",
        "repos": ["HenrikNilsson/puml-rs-renderer"],
        "build": None,
        "run": [PUML_RS_CRATE],
    },
    {
        "id": "puml",
        "title": "puml: CLI renderer shared by the three onboarded puml repos",
        "repos": ["alliecatowo/puml", "grahambrooks/puml", "kauffinger/puml"],
        "repo_path": DEFAULT_PUML_WORKTREE,
        "build": "cargo build --release --locked",
        "run": [
            '"$BIN/puml" "$SHARED/demo-sequence.puml" -o "$OUT/demo-sequence.svg"',
            '"$BIN/puml" "$SHARED/demo-class.puml" -o "$OUT/demo-class.svg"',
            '"$BIN/puml" "$REPO/examples/sequence.puml" -o "$OUT/examples-sequence.svg"',
        ],
    },
    {
        "id": "puml-lsp",
        "title": "puml-lsp: language server over TCP",
        "repos": ["trevershick/puml-lsp"],
        "skip": (
            "Does not compile with rustc 1.99: its locked `lexical-core 0.7.4` "
            "dependency fails with type errors; no older toolchain is installed."
        ),
    },
    {
        "id": "mdbook-puml",
        "title": "mdbook-puml: mdBook preprocessor turns a puml fence into inline SVG",
        "repos": ["hamaluik/mdbook-puml"],
        "skip": (
            "Old dependency `tendril 0.4.1` fails to compile with rustc 1.99 "
            "(E0793 unaligned field reference); no older toolchain is installed."
        ),
    },
    {
        "id": "mdbook-plantuml",
        "title": "mdbook-plantuml: mdBook preprocessor with plantuml-cmd on the zos shim",
        "repos": ["sytsereitsma/mdbook-plantuml"],
        "build": "cargo build --release --locked --no-default-features",
        "run": [
            'mkdir -p "$OUT/book-root/src"',
            'mkdir -p "$OUT/book-root"',
            '"$BIN/mdbook-plantuml" < "$INPUT_JSON" > "$OUT/book.out.json" 2> "$OUT/stderr.txt"',
            'python3 "$EXTRACT" "$OUT/book.out.json" "$OUT/chapter.svg"',
        ],
    },
    {
        "id": "PlanTUI",
        "title": "PlanTUI: terminal editor CLI render subcommand with PLANT_UML shim",
        "repos": ["Julien-cpsn/PlanTUI"],
        "build": "cargo build --release --locked",
        "run": [
            'mkdir -p "$OUT/render"',
            'PLANT_UML="$WRAP_BIN/plantuml" "$BIN/plantui" "$REPO/examples/bob_alice.pmu" render "$OUT/render" --extension svg > "$OUT/plantui.log" 2>&1',
            'ls -la "$OUT/render" > "$OUT/render-list.txt"',
            'cp "$OUT/render/bob_alice.svg" "$OUT/bob_alice.svg"',
        ],
    },
    {
        "id": "typst-plantuml",
        "title": "typst-plantuml: watches a Typst file and renders its plantuml block",
        "repos": ["b0x207/typst-plantuml"],
        "build": "cargo build --release --locked",
        "no_set_e": True,
        "run": [
            'mkdir -p "$OUT/src" "$OUT/assets"',
            'cat > "$OUT/src/demo.typ" <<\'EOF\'\n'
            '#if false [\n'
            '```plantuml\n'
            "' test.svg\n"
            '@startuml\n'
            'Hello -> World: Wow\n'
            '@enduml\n'
            '```\n'
            ']\n'
            '#image("test.svg")\n'
            'EOF',
            'PATH="$WRAP_BIN:$PATH" "$BIN/typst-plantuml" "$OUT/src" --asset-dir "$OUT/assets" > "$OUT/watch.log" 2>&1 &',
            'pid=$!',
            'sleep 1',
            'printf "\\n" >> "$OUT/src/demo.typ"',
            'sleep 3',
            'kill "$pid" 2>/dev/null || true',
            'wait "$pid" 2>/dev/null || true',
            'if [ ! -s "$OUT/assets/test.svg" ]; then echo "typst-plantuml wrote no SVG" >&2; exit 1; fi',
            'cp "$OUT/assets/test.svg" "$OUT/demo.svg"',
        ],
    },
    {
        "id": "supramark",
        "title": "supramark: Rust plantuml-little crate (web playground needs Node, not installed)",
        "repos": ["Actrium/supramark"],
        "skip": (
            "Build stops in graphviz-anywhere: it downloads a prebuilt native "
            "library from a v0.2.7 GitHub release asset that returns 404, and no "
            "local copy is present. The web playground also needs Node (not installed)."
        ),
    },
    {
        "id": "omaspec",
        "title": "omaspec: lint and render examples from the CLI",
        "repos": ["enhapu-afk/omaspec"],
        "build": "cargo build --release --locked -p omaspec-app",
        "run": [
            '"$BIN/omaspec" lint "$REPO/examples/ideas.puml" "$REPO/examples/launch.puml" > "$OUT/lint.txt" 2>&1',
            '"$BIN/omaspec" render "$REPO/examples/ideas.puml" --output "$OUT/ideas.svg"',
            '"$BIN/omaspec" render "$REPO/examples/launch.puml" --output "$OUT/launch.svg"',
        ],
    },
    {
        "id": "rsdoc",
        "title": "rsdoc: proc-macro embeds diagrams in rustdoc (Mermaid test suite)",
        "repos": ["cocalon/rsdoc"],
        "build": "cargo build --release --example mermaid",
        "run": [
            'cargo doc --release --no-deps --example mermaid > "$OUT/doc.log" 2>&1',
            'cp "$TARGET_DIR/doc/mermaid/index.html" "$OUT/mermaid-index.html"',
            'cp "$TARGET_DIR/doc/mermaid.min.js" "$OUT/mermaid.min.js"',
            'test -s "$OUT/mermaid-index.html"',
            'test -s "$OUT/mermaid.min.js"',
        ],
    },
    {
        "id": "PlantUML_RUST",
        "title": "PlantUML_RUST: plantuml-core example binaries write SVGs",
        "repos": ["askidmobile/PlantUML_RUST"],
        "build": "cargo build --release --locked -p plantuml-core --examples",
        "run": [
            'mkdir -p "$OUT/sequence" "$OUT/component"',
            '(cd "$OUT/sequence" && "$BIN/examples/sequence_demo") > "$OUT/sequence_demo.log" 2>&1',
            '(cd "$OUT/component" && "$BIN/examples/component_demo") > "$OUT/component_demo.log" 2>&1',
            'find "$OUT/sequence" "$OUT/component" -name "*.svg" -exec cp {} "$OUT/" \\;',
        ],
    },
    {
        "id": "katana-render-plantuml",
        "title": "katana-render-plantuml: PlantUML renderer PoC (Java JNI + jar)",
        "repos": ["HiroyukiFuruno/katana-render-plantuml"],
        "skip": "Needs a JVM and a PlantUML jar (java is not installed on this host).",
    },
    {
        "id": "nihonium",
        "title": "nihonium: egui diagramming/CASE editor",
        "repos": ["dolezvo1/nihonium"],
        "skip": "Desktop GUI (egui): run `cargo run --release` on a machine with a display.",
    },
    {
        "id": "puml-parser",
        "title": "puml-parser: Tauri desktop app that turns class diagrams into Java",
        "repos": ["looter3/puml-parser"],
        "skip": "Desktop GUI (Tauri): the frontend needs Node and `cargo tauri build` (node is not installed).",
    },
]


def run_shell(cmd, cwd, env, timeout, opts):
    return subprocess.run(
        ["bash"] + opts + ["-c", cmd],
        cwd=str(cwd), env=env, capture_output=True, text=True, timeout=timeout,
    )


def main():
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--build", dest="build", action="store_true", default=True)
    group.add_argument("--no-build", dest="build", action="store_false")
    parser.add_argument("--only", nargs="*", default=None)
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument("--build-timeout", type=int, default=2400)
    args = parser.parse_args()

    repo_root = Path(os.environ.get("PLANTUML_REPO_ROOT", DEFAULT_REPO_ROOT))
    target_root = os.environ.get("PLANTUML_DEMO_TARGET_ROOT", "")
    out_root = Path(os.environ.get("PLANTUML_DEMO_OUT", DEFAULT_OUT))
    out_root.mkdir(parents=True, exist_ok=True)

    demos = DEMOS
    if args.only:
        wanted = set(args.only)
        demos = [d for d in DEMOS if d["id"] in wanted]

    results = []
    for demo in demos:
        demo_id = demo["id"]
        out_dir = out_root / demo_id
        if out_dir.exists():
            shutil.rmtree(out_dir)
        out_dir.mkdir(parents=True)
        repo_dir = Path(demo.get("repo_path", repo_root / demo_id))
        log_path = out_dir / "log.txt"
        started = time.time()

        record = {
            "id": demo_id,
            "title": demo["title"],
            "repos": demo["repos"],
            "worktree": str(repo_dir),
            "status": "",
            "seconds": 0,
            "artifacts": [],
            "note": "",
        }

        if demo.get("skip"):
            record["status"] = "skipped"
            record["note"] = demo["skip"]
            record["seconds"] = round(time.time() - started, 1)
            results.append(record)
            print(f"[skip] {demo_id}: {demo['skip']}")
            continue

        if not repo_dir.is_dir():
            record["status"] = "failed"
            record["note"] = f"worktree missing: {repo_dir}"
            results.append(record)
            print(f"[fail] {demo_id}: {record['note']}")
            continue

        target_dir = Path(target_root) / demo_id if target_root else repo_dir / "target"
        env = dict(os.environ)
        env.update({
            "REPO": str(repo_dir),
            "OUT": str(out_dir),
            "BIN": str(target_dir / "release"),
            "SHARED": str(SHARED),
            "DEMO": str(DEMO_DIR),
            "WRAP_BIN": str(WRAP_BIN),
            "TARGET_DIR": str(target_dir),
            "CARGO_TARGET_DIR": str(target_dir),
            "PATH": f"{WRAP_BIN}:{os.environ.get('PATH', '')}",
        })

        input_json = out_dir / "mdbook-input.json"
        book_root = out_dir / "book-root"
        (book_root / "src").mkdir(parents=True, exist_ok=True)
        input_json.write_text(json.dumps(mdbook_input(book_root)))
        env["INPUT_JSON"] = str(input_json)
        extract_py = out_dir / "extract_svg.py"
        extract_py.write_text(EXTRACT_SVG)
        env["EXTRACT"] = str(extract_py)

        log_chunks = [f"$ repo: {repo_dir}"]
        status = "ok"
        note = ""
        opts = ["-u"] if demo.get("no_set_e") else ["-euo", "pipefail"]

        try:
            if args.build and demo.get("build"):
                log_chunks.append(f"$ (build) {demo['build']}")
                proc = run_shell(demo["build"], repo_dir, env,
                                 args.build_timeout, ["-euo", "pipefail"])
                log_chunks.append(proc.stdout + proc.stderr)
                if proc.returncode != 0:
                    status = "failed"
                    note = f"build failed (exit {proc.returncode})"

            if status == "ok":
                script = "\n".join(demo["run"])
                log_chunks.append(script)
                proc = run_shell(script, repo_dir, env, args.timeout, opts)
                if proc.stdout:
                    log_chunks.append(proc.stdout.rstrip())
                if proc.stderr:
                    log_chunks.append(proc.stderr.rstrip())
                if proc.returncode != 0:
                    status = "failed"
                    first = demo["run"][0].splitlines()[0][:100]
                    note = f"command failed (exit {proc.returncode}); first step: {first}"
        except subprocess.TimeoutExpired as exc:
            status = "failed"
            note = f"timeout after {exc.timeout}s"
        except Exception as exc:  # noqa: BLE001 - report any runner error
            status = "failed"
            note = f"runner error: {exc}"

        log_path.write_text("\n".join(log_chunks) + "\n")

        artifacts = []
        for path in sorted(out_dir.rglob("*")):
            if not path.is_file() or path.name in (
                "log.txt", "mdbook-input.json", "extract_svg.py"
            ):
                continue
            rel = path.relative_to(out_dir)
            if str(rel).startswith("crate/target/") or str(rel).startswith("book-root/book/"):
                continue
            artifacts.append({"path": str(rel), "bytes": path.stat().st_size})

        if status == "ok" and not any(a["bytes"] > 0 for a in artifacts):
            status = "failed"
            note = "no output artifact written"

        record["status"] = status
        record["seconds"] = round(time.time() - started, 1)
        record["note"] = note
        record["artifacts"] = artifacts
        results.append(record)
        print(f"[{status}] {demo_id}: {len(artifacts)} artifact(s) {record['seconds']}s {note}")

    write_report(out_root, results)
    (out_root / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"\nreport: {out_root / 'REPORT.md'}")
    return 0 if all(r["status"] in ("ok", "skipped") for r in results) else 1


def write_report(out_root, results):
    ok = sum(1 for r in results if r["status"] == "ok")
    skipped = sum(1 for r in results if r["status"] == "skipped")
    failed = sum(1 for r in results if r["status"] == "failed")
    lines = [
        "# PlantUML repo demos",
        "",
        f"Result: {ok} ok, {skipped} skipped, {failed} failed.",
        "",
        "| Demo | Repos | Status | Seconds | Artifacts | Note |",
        "|---|---|---|---|---|---|",
    ]
    for r in results:
        repos = ", ".join(f"`{x}`" for x in r["repos"])
        arts = ", ".join(a["path"] for a in r["artifacts"][:4])
        if len(r["artifacts"]) > 4:
            arts += f" (+{len(r['artifacts']) - 4} more)"
        lines.append(
            f"| `{r['id']}` | {repos} | {r['status']} | {r['seconds']} | {arts} | {r['note']} |"
        )
    lines.append("")
    (out_root / "REPORT.md").write_text("\n".join(lines))


if __name__ == "__main__":
    sys.exit(main())
