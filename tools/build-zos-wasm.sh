#!/usr/bin/env bash
# Build each freebuff2 zos plugin crate for wasm32-unknown-unknown and record
# the result in /tmp/zos-wasm-build-report.json (override with ZOS_WASM_REPORT).
# Crates whose wasm asset is already newer than their sources are skipped, so
# this script is safe to run from a timer or a pipelight pipeline.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPORT="${ZOS_WASM_REPORT:-/tmp/zos-wasm-build-report.json}"
ASSETS="${ROOT}/assets"
TARGET_ROOT="${ZOS_WASM_TARGET_ROOT:-/mnt/data3/kant/zos-wasm-target}"

if ! command -v cargo >/dev/null 2>&1; then
  for candidate in /nix/store/*-cargo-*/bin/cargo; do
    case "$candidate" in *auditable*) continue ;; esac
    if [ -x "$candidate" ]; then
      export PATH="$(dirname "$candidate"):$PATH"
      for rustc_wrap in /nix/store/*-rustc-wrapper-*/bin; do
        [ -x "$rustc_wrap/rustc" ] && export PATH="$rustc_wrap:$PATH"
      done
      break
    fi
  done
fi
cargo_bin="$(command -v cargo || true)"
if [ -z "$cargo_bin" ]; then
  echo "build-zos-wasm: cargo not found" >&2
  exit 1
fi

if [ -z "${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER:-}" ]; then
  for candidate in /nix/store/*-lld-*/bin/wasm-ld; do
    if [ -x "$candidate" ]; then
      export PATH="$(dirname "$candidate"):$PATH"
      export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER="$candidate"
      break
    fi
  done
fi

mkdir -p "$TARGET_ROOT" "$ASSETS"
cd "$ROOT"

python3 - "$ROOT" "$REPORT" "$ASSETS" "$TARGET_ROOT" "$cargo_bin" <<'PY'
import json, os, subprocess, sys, time
root, report_path, assets, target_root, cargo = sys.argv[1:]
crates = sorted(p for p in os.listdir(os.path.join(root, "crates")) if p.startswith("zos-"))

def source_mtime(crate_dir):
    latest = 0.0
    for dirpath, _, files in os.walk(crate_dir):
        for fn in files:
            if fn.endswith((".rs", ".toml", ".lock")):
                latest = max(latest, os.path.getmtime(os.path.join(dirpath, fn)))
    return latest

results = []
for name in crates:
    crate_dir = os.path.join(root, "crates", name)
    manifest = os.path.join(crate_dir, "Cargo.toml")
    crate_target = os.path.join(target_root, name)
    os.makedirs(crate_target, exist_ok=True)
    asset = os.path.join(assets, f"{name}.wasm")
    wasm = os.path.join(crate_target, "wasm32-unknown-unknown", "release",
                        name.replace("-", "_") + ".wasm")
    # Skip if the asset is already fresh.
    if os.path.isfile(asset) and os.path.getmtime(asset) >= source_mtime(crate_dir):
        results.append({"crate": name, "ok": True, "skipped": True,
                        "returncode": 0, "seconds": 0.0, "wasm": wasm,
                        "asset": asset, "size_bytes": os.path.getsize(asset),
                        "stderr_tail": ""})
        print(f"SKIP {name} (fresh)", flush=True)
        continue
    print(f"building {name} ...", flush=True)
    t0 = time.time()
    try:
        proc = subprocess.run([cargo, "build", "--manifest-path", manifest,
                               "--target", "wasm32-unknown-unknown", "--release",
                               "--target-dir", crate_target],
                              capture_output=True, text=True, timeout=600)
    except subprocess.TimeoutExpired:
        results.append({"crate": name, "ok": False, "skipped": False,
                        "returncode": -1, "seconds": round(time.time() - t0, 1),
                        "wasm": None, "asset": None, "size_bytes": 0,
                        "stderr_tail": "timeout"})
        print(f"FAIL {name} (timeout)", flush=True)
        continue
    ok = proc.returncode == 0 and os.path.isfile(wasm)
    size = os.path.getsize(wasm) if ok else 0
    if ok:
        import shutil
        shutil.copyfile(wasm, asset)
    results.append({"crate": name, "ok": ok, "skipped": False,
                    "returncode": proc.returncode,
                    "seconds": round(time.time() - t0, 1),
                    "wasm": wasm if ok else None,
                    "asset": asset if ok else None, "size_bytes": size,
                    "stderr_tail": (proc.stderr or "")[-1500:]})
    print(("OK " if ok else "FAIL ") + name, flush=True)

with open(report_path, "w") as fh:
    json.dump({"generated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
               "root": root, "results": results}, fh, indent=2)
print(f"report: {report_path}")
PY