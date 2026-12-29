#!/usr/bin/env bash
# package/publish the zos-repo-manager crate to Nora.
#
#   tools/publish-repo-manager.sh            package .crate + latest.json only
#   tools/publish-repo-manager.sh --publish  also cargo publish --registry nora
#
# Env: CARGO, NORA_URL (default http://127.0.0.1:4000),
#      NORA_PUBLIC_URL (default https://solana.solfunmeme.com/nora),
#      NORA_INDEX (default sparse+https://solana.solfunmeme.com/nora/cargo/index/),
#      NORA_TOKEN (exported as CARGO_REGISTRIES_NORA_TOKEN for publish).
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

NAME=zos-repo-manager
MANIFEST=crates/zos-repo-manager/Cargo.toml
OUT=${PUBLISH_OUT:-$ROOT/publish}
NORA_URL=${NORA_URL:-http://127.0.0.1:4000}
NORA_PUBLIC_URL=${NORA_PUBLIC_URL:-https://solana.solfunmeme.com/nora}
NORA_INDEX=${NORA_INDEX:-sparse+https://solana.solfunmeme.com/nora/cargo/index/}

DO_PUBLISH=0
for arg in "$@"; do
  case "$arg" in
    --publish) DO_PUBLISH=1 ;;
    *)
      printf 'usage: %s [--publish]\n' "$0" >&2
      exit 2
      ;;
  esac
done

cargo_bin() {
  if [ -n "${CARGO:-}" ] && [ -x "${CARGO:-}" ]; then printf '%s\n' "$CARGO"; return; fi
  if command -v cargo >/dev/null 2>&1; then command -v cargo; return; fi
  ls -d /nix/store/*-cargo-*/bin/cargo 2>/dev/null | grep -v auditable | head -1
}

CARGO_BIN=$(cargo_bin)
[ -n "$CARGO_BIN" ] && [ -x "$CARGO_BIN" ] || { echo "publish-repo-manager: no cargo binary" >&2; exit 1; }

VERSION=$(python3 - "$MANIFEST" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
print(m.group(1) if m else "0.0.0")
PY
)

TARGET_DIR=$("$CARGO_BIN" metadata --manifest-path "$MANIFEST" --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
mkdir -p "$OUT" "$ROOT/publish/work"

echo "== packaging $NAME $VERSION ==" >&2
"$CARGO_BIN" package --manifest-path "$MANIFEST" --allow-dirty --no-verify
CRATE="$TARGET_DIR/package/${NAME}-${VERSION}.crate"
[ -f "$CRATE" ] || { echo "publish-repo-manager: missing package $CRATE" >&2; exit 1; }
OUT_CRATE="$OUT/${NAME}-${VERSION}.crate"
install -m 644 "$CRATE" "$OUT_CRATE"

if [ "$DO_PUBLISH" -eq 1 ]; then
  INDEX_PATH="${NAME:0:2}/${NAME:2:2}/${NAME}"
  if curl -fsS -m 15 "$NORA_URL/cargo/index/$INDEX_PATH" 2>/dev/null | grep -q "\"vers\":\"${VERSION}\""; then
    echo "  $NAME $VERSION already indexed in Nora; skipping cargo publish" >&2
  else
    if [ -n "${NORA_TOKEN:-}" ]; then
      export CARGO_REGISTRIES_NORA_TOKEN="$NORA_TOKEN"
    fi
    echo "== publishing $NAME $VERSION to Nora ==" >&2
    "$CARGO_BIN" --config "registries.nora.index=\"$NORA_INDEX\"" publish \
      --manifest-path "$MANIFEST" --registry nora --allow-dirty --no-verify
  fi
fi

python3 - "$OUT/${NAME}-latest.json" "$NAME" "$VERSION" "$OUT_CRATE" "$NORA_URL" "$NORA_PUBLIC_URL" "$NORA_INDEX" "$ROOT/crates/zos-repo-manager/target/release/libzos_repo_manager.so" <<'PY'
import hashlib, json, os, sys, time
path, name, version, crate, nora_url, nora_public, index, plugin = sys.argv[1:9]
data = open(crate, "rb").read()
doc = {
    "name": name,
    "version": version,
    "packaged_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "crate": os.path.basename(crate),
    "crate_path": crate,
    "crate_bytes": len(data),
    "crate_sha256": hashlib.sha256(data).hexdigest(),
    "nora_index": index,
    "nora_api": f"{nora_url}/cargo/api/v1/crates/{name}/{version}/download",
    "nora_public_download": f"{nora_public.rstrip('/')}/cargo/api/v1/crates/{name}/{version}/download",
    "plugin": "crates/zos-repo-manager/target/release/libzos_repo_manager.so",
    "plugin_built": os.path.exists(plugin),
    "manifest": "deploy/zos-repo-manager.manifest.json",
    "github": "https://github.com/jmikedupont2/freebuff2",
    "page": "https://freebuff2-repo-manager.pages.dev/",
    "worker_page": "https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/repo-manager",
}
tmp = path + ".tmp"
with open(tmp, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2)
    f.write("\n")
os.replace(tmp, path)
print(json.dumps(doc, indent=2))
PY
