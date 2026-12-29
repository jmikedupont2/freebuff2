#!/usr/bin/env bash
# package-pipeline-worker.sh - round-robin package pipeline processor
# Processes one crate per iteration: git, native, nix, wasm, nora, ipfs, github
set -eu
STATUS=/mnt/data3/kant/package-pipeline-status.json
CRATES_DIR=/home/mdupont/projects/freebuff2/crates
ROOT=/home/mdupont/projects/freebuff2
mkdir -p /tmp
python3 - "$STATUS" "$CRATES_DIR" "$ROOT" <<'PY'
import json, os, sys, time, subprocess, pathlib
status_path, crates_dir, root = sys.argv[1], sys.argv[2], sys.argv[3]
crates = sorted(p.name for p in pathlib.Path(crates_dir).glob("zos-*") if p.is_dir())
# load existing
try:
    data = json.loads(pathlib.Path(status_path).read_text())
except Exception:
    data = {"crates": {}, "updated_at": 0}
crates_state = data.setdefault("crates", {})
# pick one crate to process this run (round robin by oldest updated_at)
def age(name):
    return crates_state.get(name, {}).get("updated_at", 0)
target = min(crates, key=age) if crates else None
if target is None:
    print("no crates"); sys.exit(0)
cdir = pathlib.Path(crates_dir) / target
st = crates_state.setdefault(target, {"stages": {}})
stages = st.setdefault("stages", {})
def setstage(name, ok, detail=""):
    stages[name] = {"status": "done" if ok else "fail", "detail": detail, "ts": int(time.time())}
# git
try:
    out = subprocess.run(["git","-C",root,"ls-files",f"crates/{target}"], capture_output=True, text=True)
    setstage("git", bool(out.stdout.strip()), "tracked" if out.stdout.strip() else "untracked")
except Exception as e:
    setstage("git", False, str(e))
# native build
manifest = pathlib.Path(root) / "crates" / target / "Cargo.toml"
try:
    r = subprocess.run(["cargo","build","--release","--manifest-path", str(manifest)],
                       cwd=root, capture_output=True, text=True, timeout=300)
    so = pathlib.Path(root) / "crates" / target / "target" / "release" / f"lib{target.replace('-','_')}.so"
    ok = r.returncode == 0 and so.exists()
    setstage("native", ok, (r.stderr or r.stdout)[-200:] if not ok else f"{so} ({so.stat().st_size} bytes)")
except Exception as e:
    setstage("native", False, str(e))
# nix
nixf = pathlib.Path(root)/"nix"/"artifacts"/f"{target}.nix"
setstage("nix", nixf.exists(), str(nixf) if nixf.exists() else "missing")
# wasm
wasm = pathlib.Path(root)/"assets"/f"{target}.wasm"
setstage("wasm", wasm.exists(), str(wasm) if wasm.exists() else "missing")
# nora health
try:
    import urllib.request
    with urllib.request.urlopen("http://127.0.0.1:4000/health", timeout=5) as r:
        h = json.loads(r.read())
    setstage("nora", True, f"storage {h.get('storage',{}).get('total_size_bytes','?')}")
except Exception as e:
    setstage("nora", False, str(e))
# ipfs export (check staged file in cloudflare/assets)
cf = pathlib.Path(root)/"cloudflare"/"assets"/"files"
setstage("ipfs", cf.exists() and any(cf.iterdir()) if cf.exists() else False, str(cf))
# github (check committed)
try:
    out = subprocess.run(["git","-C",root,"log","--oneline","-1","--",f"crates/{target}"], capture_output=True, text=True)
    setstage("github", bool(out.stdout.strip()), out.stdout.strip()[:80])
except Exception as e:
    setstage("github", False, str(e))
st["updated_at"] = int(time.time())
data["updated_at"] = int(time.time())
pathlib.Path(status_path).write_text(json.dumps(data, indent=2))
# also update the plan service status.json (point-level)
try:
    crates_list = sorted(p.name for p in pathlib.Path(crates_dir).glob("zos-*") if p.is_dir())
    stages_list = ["git","native build","nix build","wasm build","nora build","ipfs export","github publishing"]
    idx = 1
    pointmap = {}
    for c in crates_list:
        for s in stages_list:
            pointmap[(c, s)] = idx
            idx += 1
    # map worker stage name -> plan stage name
    w2p = {"git":"git","native":"native build","nix":"nix build","wasm":"wasm build","nora":"nora build","ipfs":"ipfs export","github":"github publishing"}
    plan_status_paths = [pathlib.Path("/mnt/data3/kant/tile-plan-nora/state/status.json"),
                        pathlib.Path("/mnt/data3/kant/tile-plan-flow/state/status.json")]
    for plan_status_path in plan_status_paths:
        try:
            plan_st = json.loads(plan_status_path.read_text())
        except Exception:
            plan_st = {"recorded": None, "points": {}}
        pts = plan_st.setdefault("points", {})
        for wname, pname in w2p.items():
            n = pointmap.get((target, pname))
            if n is None: continue
            info = stages.get(wname, {})
            stt = "done" if info.get("status") == "done" else ("partial" if info.get("status") == "fail" else "not started")
            pts[str(n)] = {"status": stt, "evidence": info.get("detail", "")[:200]}
        plan_st["recorded"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        plan_status_path.write_text(json.dumps(plan_st, indent=2, sort_keys=True))
except Exception as e:
    print("plan status update failed:", e)
print(f"processed {target}")
PY