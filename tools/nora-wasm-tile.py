#!/usr/bin/env python3
"""kant-tile/1 exec provider: Nora registry dedupe + WASM ZOS plugin status.

Reads one TileRequest JSON on stdin and returns a rendered HTML page. Data comes
from /mnt/data1/nora/storage (read-only, cached), /tmp/zos-wasm-build-report.json,
the vendormod state files, and the Nora registry health endpoint. No registry
data is changed unless an explicit control action is requested via ?action=...
"""
from __future__ import annotations

import html
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

NORA_STORAGE = Path(os.environ.get("NORA_STORAGE", "/mnt/data1/nora/storage"))
WASM_REPORT = Path(os.environ.get("ZOS_WASM_REPORT", "/tmp/zos-wasm-build-report.json"))
VENDORMOD_HOME = Path(os.environ.get("VENDORMOD_HOME", "/mnt/data3/vendormod"))
CRATE_INDEX = VENDORMOD_HOME / "crate-index.tsv"
STATE_FILE = VENDORMOD_HOME / "state.json"
ROOT = Path(os.environ.get("FREEBUFF2_ROOT", "/home/mdupont/projects/freebuff2"))
ASSETS = ROOT / "assets"
NORA_HEALTH = os.environ.get("NORA_HEALTH_URL", "http://127.0.0.1:4000/health")
CACHE_PATH = Path(os.environ.get("NORA_WASM_CACHE", "/tmp/nora-wasm-tile-cache.json"))
LAST_ACTION_PATH = Path(os.environ.get("NORA_WASM_LAST_ACTION", "/tmp/nora-wasm-last-action.json"))

NORA_STATUS_TTL = 120
DISK_TTL = 60


def esc(v) -> str:
    return html.escape(str(v if v is not None else ""))


def _cache_load() -> dict:
    try:
        return json.loads(CACHE_PATH.read_text())
    except Exception:  # noqa: BLE001
        return {}


def _cache_save(data: dict) -> None:
    try:
        tmp = CACHE_PATH.with_suffix(".tmp")
        tmp.write_text(json.dumps(data))
        os.replace(tmp, CACHE_PATH)
    except Exception:  # noqa: BLE001
        pass


def nora_status(force: bool = False) -> dict:
    now = time.time()
    cache = _cache_load()
    entry = cache.get("nora_status") or {}
    if (not force) and entry and (now - float(entry.get("at", 0))) < NORA_STATUS_TTL:
        return entry.get("data", {})
    cargo = NORA_STORAGE / "cargo"
    crates = 0
    dup = 0
    extra = 0
    samples = []
    if cargo.is_dir():
        for crate_dir in cargo.iterdir():
            if not crate_dir.is_dir():
                continue
            crates += 1
            versions = [p for p in crate_dir.iterdir() if p.is_dir()]
            if len(versions) > 1:
                dup += 1
                extra += len(versions) - 1
                if len(samples) < 8:
                    samples.append([crate_dir.name, sorted(p.name for p in versions)])
    data = {"crates": crates, "duplicates": dup, "extra_versions": extra,
            "samples": samples, "storage": str(NORA_STORAGE)}
    cache["nora_status"] = {"at": now, "data": data}
    _cache_save(cache)
    return data


def wasm_status(force: bool = False) -> dict:
    now = time.time()
    cache = _cache_load()
    entry = cache.get("wasm_status") or {}
    if (not force) and entry and (now - float(entry.get("at", 0))) < NORA_STATUS_TTL:
        return entry.get("data", {})
    if not WASM_REPORT.is_file():
        data = {"available": False, "results": [], "path": str(WASM_REPORT)}
    else:
        try:
            raw = json.loads(WASM_REPORT.read_text())
        except Exception as exc:  # noqa: BLE001
            data = {"available": False, "error": str(exc), "path": str(WASM_REPORT)}
        else:
            results = raw.get("results", [])
            ok = sum(1 for r in results if r.get("ok"))
            data = {"available": True, "results": results, "ok": ok,
                    "total": len(results), "path": str(WASM_REPORT),
                    "generated_at": raw.get("generated_at")}
    cache["wasm_status"] = {"at": now, "data": data}
    _cache_save(cache)
    return data


def vendormod_status() -> dict:
    roots = 0
    if CRATE_INDEX.is_file():
        for line in CRATE_INDEX.read_text().splitlines():
            if line.strip() and not line.startswith("#"):
                roots += 1
    state = {}
    if STATE_FILE.is_file():
        try:
            state = json.loads(STATE_FILE.read_text())
        except Exception:  # noqa: BLE001
            state = {}
    return {"roots": roots, "cursor": state.get("cursor"),
            "total_roots": state.get("total_roots"), "done": state.get("done"),
            "batches": state.get("batches")}


def disk_status() -> dict:
    now = time.time()
    cache = _cache_load()
    entry = cache.get("disk_status") or {}
    if entry and (now - float(entry.get("at", 0))) < DISK_TTL:
        return entry.get("data", {})
    nora_size = None
    try:
        with urllib.request.urlopen(NORA_HEALTH, timeout=5) as resp:
            health = json.loads(resp.read())
        nora_size = (health.get("storage") or {}).get("total_size_bytes")
    except Exception:  # noqa: BLE001
        nora_size = None
    try:
        usage = shutil.disk_usage(str(NORA_STORAGE) if NORA_STORAGE.exists() else "/")
    except Exception:  # noqa: BLE001
        usage = None
    wasm_bytes = 0
    wasm_files = 0
    if ASSETS.is_dir():
        for p in ASSETS.glob("zos-*.wasm"):
            try:
                wasm_bytes += p.stat().st_size
                wasm_files += 1
            except OSError:
                pass
    data = {
        "nora_size_bytes": nora_size,
        "fs_total_bytes": getattr(usage, "total", None),
        "fs_free_bytes": getattr(usage, "free", None),
        "wasm_assets_bytes": wasm_bytes,
        "wasm_assets_count": wasm_files,
    }
    cache["disk_status"] = {"at": now, "data": data}
    _cache_save(cache)
    return data


def human_bytes(n) -> str:
    if n is None:
        return "—"
    n = float(n)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if abs(n) < 1024 or unit == "TB":
            if unit == "B":
                return f"{int(n)} B"
            return f"{n:.1f} {unit}"
        n /= 1024
    return f"{n:.1f} TB"


def load_last_action() -> dict | None:
    try:
        return json.loads(LAST_ACTION_PATH.read_text())
    except Exception:  # noqa: BLE001
        return None


def save_last_action(data: dict) -> None:
    try:
        LAST_ACTION_PATH.write_text(json.dumps(data))
    except Exception:  # noqa: BLE001
        pass


def run_action(action: str, request: dict) -> dict:
    started = time.time()
    results = {"action": action, "started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(started))}
    try:
        if action == "dedupe":
            proc = subprocess.run(
                ["python3", "tools/dedupe-nora-crates.py"],
                cwd=str(ROOT), capture_output=True, text=True, timeout=60)
            results.update({"ok": proc.returncode == 0, "returncode": proc.returncode,
                            "output": (proc.stdout + proc.stderr)[-2000:]})
            # invalidate cache
            cache = _cache_load()
            cache.pop("nora_status", None)
            _cache_save(cache)
        elif action == "dedupe-apply":
            if str(request.get("query", {}).get("confirm", "")).lower() not in ("1", "true", "yes"):
                return {"action": action, "confirm_required": True}
            proc = subprocess.run(
                ["python3", "tools/dedupe-nora-crates.py", "--apply"],
                cwd=str(ROOT), capture_output=True, text=True, timeout=300)
            results.update({"ok": proc.returncode == 0, "returncode": proc.returncode,
                            "output": (proc.stdout + proc.stderr)[-2000:]})
            cache = _cache_load()
            cache.pop("nora_status", None)
            _cache_save(cache)
        elif action == "wasm-build":
            proc = subprocess.run(
                ["bash", "tools/build-zos-wasm.sh"],
                cwd=str(ROOT), capture_output=True, text=True, timeout=300)
            results.update({"ok": proc.returncode == 0, "returncode": proc.returncode,
                            "output": (proc.stdout + proc.stderr)[-2000:]})
            cache = _cache_load()
            cache.pop("wasm_status", None)
            _cache_save(cache)
        elif action == "pipelight":
            proc = subprocess.run(
                ["pipelight", "run", "nora-wasm"],
                cwd=str(ROOT), capture_output=True, text=True, timeout=300)
            results.update({"ok": proc.returncode == 0, "returncode": proc.returncode,
                            "output": (proc.stdout + proc.stderr)[-2000:]})
        elif action == "vendormod-index":
            proc = subprocess.run(
                ["zos", "vendormod", "index"],
                cwd=str(ROOT), capture_output=True, text=True, timeout=120)
            results.update({"ok": proc.returncode == 0, "returncode": proc.returncode,
                            "output": (proc.stdout + proc.stderr)[-2000:]})
        else:
            results.update({"ok": False, "error": f"unknown action: {action}"})
    except subprocess.TimeoutExpired:
        results.update({"ok": False, "error": "command timed out"})
    except FileNotFoundError as exc:
        results.update({"ok": False, "error": str(exc)})
    except Exception as exc:  # noqa: BLE001
        results.update({"ok": False, "error": str(exc)})
    results["finished_at"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    results["duration_s"] = round(time.time() - started, 1)
    return results


def respond(status: int, body: str, content_type: str = "text/html; charset=utf-8") -> None:
    json.dump({"status": status, "content_type": content_type, "headers": {},
               "body": body}, sys.stdout)
    sys.stdout.write("\n")


def render_action_result(ar: dict) -> str:
    if ar.get("confirm_required"):
        return (
            "<div class='action-result warn'>"
            "<p><strong>Confirm dedupe apply?</strong> This moves extra crate versions into a dated backup directory. Nothing is deleted.</p>"
            "<p><a class='btn danger' href='/tile/nora-wasm?action=dedupe-apply&confirm=1'>Yes, apply dedupe</a> "
            "<a class='btn' href='/tile/nora-wasm'>Cancel</a></p></div>"
        )
    ok = ar.get("ok")
    cls = "ok" if ok else "fail"
    out = esc(ar.get("output") or ar.get("error") or "")
    return (
        f"<div class='action-result {cls}'>"
        f"<p><strong>{esc(ar.get('action'))}</strong>: "
        f"{'ok' if ok else 'failed'} ({esc(ar.get('duration_s'))}s)</p>"
        f"<pre>{out}</pre>"
        f"<p><a class='btn' href='/tile/nora-wasm'>Back to status</a></p></div>"
    )


def render(ns: dict, ws: dict, vs: dict, ds: dict, last_action: dict | None,
          action_result: dict | None) -> str:
    rows = "".join(
        f"<tr><td>{esc(c)}</td><td>{esc(', '.join(v))}</td></tr>"
        for c, v in ns.get("samples", [])
    )
    wasm_rows = "".join(
        f"<tr><td>{esc(r['crate'])}</td><td>{'ok' if r.get('ok') else 'fail'}"
        f"{' (skipped)' if r.get('skipped') else ''}</td>"
        f"<td>{r.get('size_bytes', 0)}</td></tr>" for r in ws.get("results", [])
    )
    last = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    action_html = ""
    if action_result:
        action_html = render_action_result(action_result)
    elif last_action:
        action_html = (
            f"<div class='action-result dim'>Last action: <strong>{esc(last_action.get('action'))}</strong> "
            f"{'ok' if last_action.get('ok') else 'failed'} at {esc(last_action.get('finished_at'))}</div>"
        )

    return f"""<!doctype html><html><head><meta charset="utf-8">
<title>Nora WASM distribution</title>
<meta http-equiv="refresh" content="30">
<style>
body{{font-family:ui-monospace,monospace;background:#0b0d10;color:#d7dde5;padding:20px}}
h1,h2{{color:#f2c14e}} table{{border-collapse:collapse;width:100%;margin:8px 0}}
td,th{{border:1px solid #2a2f3a;padding:4px 8px;font-size:12px}}
.dim{{color:#8a93a3}} code{{color:#ff8a5c}}
.live{{color:#5ce08a;font-weight:600}} .fail{{color:#ff6b6b}}
.btn{{display:inline-block;margin:4px 6px 4px 0;padding:6px 12px;background:#1a2332;border:1px solid #2a2f3a;border-radius:6px;color:#d7dde5;text-decoration:none;font-size:12px;cursor:pointer}}
.btn:hover{{background:#22304a}} .btn.danger{{border-color:#ff6b6b;color:#ff6b6b}}
.action-result{{margin:12px 0;padding:10px;border:1px solid #2a2f3a;border-radius:6px;background:#11161f}}
.action-result.ok{{border-color:#5ce08a}} .action-result.fail{{border-color:#ff6b6b}}
.action-result.warn{{border-color:#f2c14e}} .action-result.dim{{opacity:.8}}
.action-result pre{{max-height:220px;overflow:auto;background:#0a0e14;padding:8px;border-radius:4px;font-size:11px;white-space:pre-wrap}}
.controls{{margin:10px 0}}
</style>
<script>setTimeout(function(){{location.reload();}},30000);</script>
</head><body>
<h1>Nora registry + WASM ZOS plugins <span class="live">● live</span></h1>
<p class="dim">Read-only status tile. Auto-refreshes every 30s. Last rendered: {esc(last)} UTC.</p>
{action_html}

<div class="controls">
  <a class="btn" href="/tile/nora-wasm">Refresh</a>
  <a class="btn" href="/tile/nora-wasm?action=dedupe">Run dedupe (dry run)</a>
  <a class="btn" href="/tile/nora-wasm?action=dedupe-apply">Apply dedupe</a>
  <a class="btn" href="/tile/nora-wasm?action=wasm-build">Rebuild WASM</a>
  <a class="btn" href="/tile/nora-wasm?action=pipelight">Run pipelight pipeline</a>
  <a class="btn" href="/tile/nora-wasm?action=vendormod-index">Rebuild vendormod index</a>
</div>

<h2>Nora registry dedupe</h2>
<p>storage: <code>{esc(ns['storage'])}</code></p>
<p>crates: {ns['crates']} | crates with duplicate versions: {ns['duplicates']} |
extra versions: {ns['extra_versions']}</p>
<table><tr><th>crate</th><th>versions</th></tr>{rows}</table>
<p class="dim">Dry-run report: <code>python3 tools/dedupe-nora-crates.py</code> (add --apply to move extras to a dated backup).</p>

<h2>WASM ZOS plugin builds</h2>
<p>report: <code>{esc(ws['path'])}</code> {'available' if ws.get('available') else 'missing'}</p>
{'<p>ok: ' + str(ws.get('ok')) + ' / ' + str(ws.get('total')) + ' (generated ' + esc(ws.get('generated_at')) + ')</p>' if ws.get('available') else '<p class="dim">Run tools/build-zos-wasm.sh to generate it.</p>'}
<table><tr><th>crate</th><th>result</th><th>bytes</th></tr>{wasm_rows}</table>

<h2>Vendormod</h2>
<p>crate roots: {vs['roots']} | cursor: {vs['cursor']} / {vs['total_roots']} |
batches: {vs['batches']} | done: {vs['done']}</p>
<p class="dim">Controller: 127.0.0.1:8890. Run <code>zos vendormod index</code> to rebuild the crate index.</p>

<h2>Disk usage</h2>
<p>Nora storage size: <strong>{human_bytes(ds['nora_size_bytes'])}</strong>
({ds['nora_size_bytes'] if ds['nora_size_bytes'] is not None else '—'} bytes)</p>
<p>Filesystem (/mnt/data1): total {human_bytes(ds['fs_total_bytes'])} |
free {human_bytes(ds['fs_free_bytes'])}</p>
<p>WASM assets: {ds['wasm_assets_count']} files, {human_bytes(ds['wasm_assets_bytes'])}</p>

<h2>Commands</h2>
<pre>python3 tools/dedupe-nora-crates.py
tools/build-zos-wasm.sh
pipelight run nora-wasm
python3 tools/nora-wasm-tile.py &lt; /dev/null</pre>
</body></html>"""


def main() -> int:
    try:
        request = json.load(sys.stdin)
    except Exception:  # noqa: BLE001
        request = {}
    query = request.get("query") or {}
    action = str(query.get("action", "")).strip().lower()

    action_result = None
    if action:
        # Inject query into request for confirm handling
        request["query"] = query
        action_result = run_action(action, request)
        save_last_action(action_result)

    force = str(query.get("fresh", "")).strip().lower() in {"1", "true", "yes", "on"}
    ns = nora_status(force=force or bool(action))
    ws = wasm_status(force=force or bool(action))
    vs = vendormod_status()
    ds = disk_status()
    last_action = load_last_action()

    # If an action just ran, don't show stale last_action duplicate; show result instead
    if action_result:
        last_action = None

    respond(200, render(ns, ws, vs, ds, last_action, action_result))
    return 0


if __name__ == "__main__":
    sys.exit(main())