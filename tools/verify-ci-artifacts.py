#!/usr/bin/env python3
"""Verify GitHub Actions three-phase packages and their local rebuild.

Reads a downloaded `freebuff2-three-phase-<sha>` artifact (phase2/ and phase3/
ELF + wasm), collects the ELF/wasm files from local Nix build paths, and
writes a Markdown report:

  * sha256 of every CI package, phase3 vs phase2;
  * sha256 of the local rebuild of the same commit, vs the CI phase3 package;
  * format and functional checks: ELF type, ldd, executable selftest,
    plugin load/export, wasm validation.

Usage:
  tools/verify-ci-artifacts.py --ci-dir DIR --paths PATHS.txt --out REPORT.md
"""
import argparse
import hashlib
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

WASM_OPT_CANDIDATES = [
    "/nix/store/9jkpw0sws1134333z8690i1plw5xzbyb-binaryen-125/bin/wasm-opt",
]


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run(cmd, timeout=60):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return p.returncode, (p.stdout + p.stderr).strip()
    except Exception as e:  # noqa: BLE001
        return 127, str(e)


def collect_outputs(paths_txt, dest):
    """Copy ELF/wasm files from Nix output paths like in-distro-build.sh."""
    elf, wasm = dest / "elf", dest / "wasm"
    elf.mkdir(parents=True, exist_ok=True)
    wasm.mkdir(parents=True, exist_ok=True)
    missing = []
    for line in pathlib.Path(paths_txt).read_text().splitlines():
        if "=" not in line:
            continue
        name, path = line.split("=", 1)
        path = path.strip()
        if name.startswith(("freebuff2-iso", "freebuff2-chroot")):
            continue
        root = pathlib.Path(path)
        if not root.exists():
            missing.append(name)
            continue
        for sub, pat in (("lib", "*.so"), ("bin", "*"), ("share/freebuff2/wasm", "*.wasm")):
            d = root / sub
            if not d.is_dir():
                continue
            for f in sorted(d.glob(pat)):
                if not f.is_file():
                    continue
                if sub == "bin" and not os.access(f, os.X_OK):
                    continue
                target = wasm if (sub.startswith("share") and f.suffix == ".wasm") else elf
                dst = target / f.name
                if dst.exists():
                    dst.chmod(0o644)
                shutil.copyfile(f.resolve(), dst)
                dst.chmod(0o755 if os.access(f, os.X_OK) else 0o644)
    return missing


def find_wasm_opt():
    for c in WASM_OPT_CANDIDATES:
        if pathlib.Path(c).is_file():
            return c
    for d in pathlib.Path("/nix/store").glob("*-binaryen-*/bin/wasm-opt"):
        return str(d)
    return shutil.which("wasm-opt")


def check_elf(path):
    """Return (kind, notes)."""
    rc, out = run(["readelf", "-h", str(path)])
    kind = "?"
    if rc == 0:
        if "DYN (Position-Independent Executable" in out or "DYN (Shared object file)" in out:
            kind = "PIE" if "Position-Independent Executable" in out else "SO"
    notes = []
    rc, ldd = run(["ldd", str(path)])
    if rc != 0 or "not found" in ldd:
        notes.append("ldd: " + "; ".join(l for l in ldd.splitlines() if "not found" in l or rc != 0))
    if kind == "SO":
        rc, out = run(["nm", "-D", "--defined-only", str(path)])
        if rc == 0 and "zos_plugin_init" in out:
            notes.append("exports zos_plugin_init")
        else:
            notes.append("no zos_plugin_init export (library crate)")
    else:
        notes.append(run_executable(path))
    return kind, "; ".join(n for n in notes if n)


def run_executable(path):
    name = path.name
    tests = {
        "cf-deploy": [["selftest", "--json"]],
        "zos-bootstrap": [["self-check"], ["--version"]],
        "zos-disk-usage": [["--version"], ["--help"]],
    }.get(name, [["--help"]])
    for args in tests:
        rc, out = run([str(path)] + args)
        if rc == 0 and out:
            first = out.splitlines()[0][:60]
            return f"ran `{' '.join(args)}` rc=0 ({first})"
    return f"ran `{' '.join(tests[-1])}` failed"


def check_wasm(path, wasm_opt):
    if not wasm_opt:
        return "no wasm-opt"
    rc, out = run([wasm_opt, "--all-features", str(path), "-o", "/dev/null"])
    if rc != 0 or "wasm-validator error" in out:
        return "INVALID: " + out.splitlines()[0][:80] if out else f"INVALID rc={rc}"
    return "valid (wasm-opt)"


def ci_files(ci_dir, phase):
    out = {}
    for d in ("elf", "wasm"):
        p = ci_dir / phase / d
        if p.is_dir():
            for f in sorted(p.iterdir()):
                if f.is_file():
                    out[f.name] = f
    return out


def check_failed(name, note):
    low = note.lower()
    if "invalid" in low or "failed" in low or "not found" in low:
        return True
    if name.startswith("libzos_") and name.endswith(".so") and "zos_plugin_init" not in low:
        return True
    if name.endswith(".wasm") and "valid" not in low:
        return True
    return False


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ci-dir")
    ap.add_argument("--packages-dir", help="verify packages in DIR/elf and DIR/wasm only")
    ap.add_argument("--paths")
    ap.add_argument("--out", required=True)
    ap.add_argument("--ci-paths", help="CI phase3 paths.txt to compare Nix output paths")
    ap.add_argument("--title", default="freebuff2 three-phase CI packages rebuild test")
    args = ap.parse_args()
    wasm_opt = find_wasm_opt()

    if args.packages_dir:
        pkgs = pathlib.Path(args.packages_dir)
        files = {}
        for d in ("elf", "wasm"):
            p = pkgs / d
            if p.is_dir():
                for f in sorted(p.iterdir()):
                    if f.is_file():
                        files[f.name] = f
        rows, ok = [], True
        for name in sorted(files):
            f = files[name]
            if f.suffix == ".wasm":
                kind, note = "wasm", check_wasm(f, wasm_opt)
            else:
                kind, note = check_elf(f)
            bad = check_failed(name, note)
            ok = ok and not bad
            rows.append((name, kind, f.stat().st_size, sha256(f), note, "fail" if bad else "ok"))
        lines = [f"# {args.title}", ""]
        lines.append(f"- Packages dir: `{pkgs}`")
        lines.append(f"- Packages: {len(rows)} ({sum(1 for r in rows if r[1] != 'wasm')} ELF, "
                     f"{sum(1 for r in rows if r[1] == 'wasm')} wasm)")
        lines.append(f"- Checks passed: {sum(1 for r in rows if r[5] == 'ok')}/{len(rows)}")
        lines.append("")
        lines.append("| file | kind | size | sha256 | result | check |")
        lines.append("|---|---|---:|---|---|---|")
        for name, kind, size, sha, note, result in rows:
            lines.append(f"| `{name}` | {kind} | {size} | `{sha[:16]}` | {result} | {note} |")
        lines.append("")
        pathlib.Path(args.out).write_text("\n".join(lines) + "\n")
        print("\n".join(lines))
        sys.exit(0 if ok else 1)

    if not args.ci_dir or not args.paths:
        ap.error("--ci-dir and --paths are required unless --packages-dir is given")
    ci_dir = pathlib.Path(args.ci_dir)
    ci_p2 = ci_files(ci_dir, "phase2")
    ci_p3 = ci_files(ci_dir, "phase3")
    wasm_opt = find_wasm_opt()

    tmp = pathlib.Path(tempfile.mkdtemp(prefix="verify-ci-artifacts."))
    try:
        missing = collect_outputs(args.paths, tmp)
        rebuilt = {}
        for d in ("elf", "wasm"):
            for f in sorted((tmp / d).iterdir()):
                rebuilt[f.name] = f

        names = sorted(set(ci_p3) | set(rebuilt))
        rows = []
        ok = True
        for name in names:
            ci = ci_p3.get(name)
            rb = rebuilt.get(name)
            p2 = ci_p2.get(name)
            ci_sha = sha256(ci) if ci else "-"
            p2_sha = sha256(p2) if p2 else "-"
            rb_sha = sha256(rb) if rb else "-"
            match = "yes" if ci and rb and ci_sha == rb_sha else "no"
            if match != "yes":
                ok = False
            if ci and ci.suffix == ".wasm":
                kind = "wasm"
                note = check_wasm(ci, wasm_opt)
            elif ci:
                kind, note = check_elf(ci)
            else:
                kind, note = "?", "missing in CI artifact"
            if rb:
                if rb.suffix == ".wasm":
                    rb_note = check_wasm(rb, wasm_opt)
                else:
                    _, rb_note = check_elf(rb)
                if rb_note and rb_note != note:
                    note += f" | rebuilt: {rb_note}"
            rows.append((name, kind, ci.stat().st_size if ci else 0,
                         ci_sha, p2_sha, rb_sha, match, note))

        path_rows = []
        if args.ci_paths:
            def load_paths(p):
                out = {}
                for line in pathlib.Path(p).read_text().splitlines():
                    if "=" in line:
                        k, v = line.split("=", 1)
                        out[k.strip()] = v.strip()
                return out
            ci_paths = load_paths(args.ci_paths)
            rb_paths = load_paths(args.paths)
            for k in sorted(set(ci_paths) | set(rb_paths)):
                path_rows.append((k, ci_paths.get(k, "-"), rb_paths.get(k, "-"),
                                  "yes" if ci_paths.get(k) and ci_paths.get(k) == rb_paths.get(k) else "no"))

        lines = [f"# {args.title}", ""]
        lines.append(f"- CI artifact: `{ci_dir}`")
        lines.append(f"- Local rebuild paths: `{args.paths}`")
        lines.append(f"- Packages: {len(ci_p3)} CI phase3 files, {len(rebuilt)} rebuilt files")
        lines.append(f"- Missing Nix outputs: {', '.join(missing) if missing else 'none'}")
        lines.append(f"- Reproducible (sha256 equal to CI phase3): "
                     f"{sum(1 for r in rows if r[6] == 'yes')}/{len(rows)}")
        if path_rows:
            lines.append(f"- Nix output paths equal to CI phase3: "
                         f"{sum(1 for r in path_rows if r[3] == 'yes')}/{len(path_rows)}")
        lines.append("")
        if path_rows:
            lines.append("## Nix output paths")
            lines.append("")
            lines.append("| target | CI phase3 path | local rebuild path | same |")
            lines.append("|---|---|---|---|")
            for k, cp, rp, same in path_rows:
                lines.append(f"| `{k}` | `{cp}` | `{rp}` | {same} |")
            lines.append("")
        lines.append("| file | kind | size | CI phase3 sha256 | CI phase2 sha256 | rebuilt sha256 | match | check |")
        lines.append("|---|---|---:|---|---|---|---|---|")
        for name, kind, size, ci_sha, p2_sha, rb_sha, match, note in rows:
            lines.append(
                f"| `{name}` | {kind} | {size} | `{ci_sha[:16]}` | `{p2_sha[:16]}` | "
                f"`{rb_sha[:16]}` | {match} | {note} |"
            )
        lines.append("")
        lines.append("`match` compares the local rebuild sha256 with the CI phase3 package.")
        lines.append("CI phase2 is the first in-chroot build; CI phase3 is the rebuild from "
                     "the published source archive in a fresh chroot.")
        lines.append("")
        pathlib.Path(args.out).write_text("\n".join(lines) + "\n")
        print("\n".join(lines))
        sys.exit(0 if ok else 2)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
