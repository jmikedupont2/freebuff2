#!/usr/bin/env bash
# Stage the Rust/WASM browser chat assets and the published artifact registry
# (native binary, WASM core, zos plugin, git archive/bundle, Nix files, chat
# rooms, and the central aggregator) into cloudflare/assets/ for
# `wrangler deploy`. Generated outputs are ignored by git; sources live in the
# repo and are built by tools/build-wasm.sh + cargo.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [ ! -f assets/ipfs-core.wasm ]; then
  echo "stage-cloudflare: assets/ipfs-core.wasm missing; run tools/build-wasm.sh first" >&2
  exit 1
fi
if [ ! -f assets/disk-usage.wasm ]; then
  echo "stage-cloudflare: assets/disk-usage.wasm missing; run tools/build-wasm.sh first" >&2
  exit 1
fi
if [ ! -f assets/disk-usage-data.json ]; then
  echo "stage-cloudflare: assets/disk-usage-data.json missing; run crates/zos-disk-usage/target/release/zos-disk-usage snapshot --out assets/disk-usage-data.json" >&2
  exit 1
fi

mkdir -p cloudflare/assets/files cloudflare/assets/nix
cp assets/chat.html cloudflare/assets/chat.html
cp assets/chat.js cloudflare/assets/chat.js
cp assets/ipfs-core.wasm cloudflare/assets/ipfs-core.wasm
cp assets/disk-usage.html cloudflare/assets/disk-usage.html
cp assets/disk-usage.js cloudflare/assets/disk-usage.js
cp assets/disk-usage.wasm cloudflare/assets/disk-usage.wasm
cp assets/disk-usage-data.json cloudflare/assets/disk-usage-data.json
if [ ! -f cloudflare/assets/files/.gitkeep ]; then
  touch cloudflare/assets/files/.gitkeep
fi

PUBLIC_BASE="${PUBLIC_BASE:-https://freebuff2-ipfs-public.purple-fire-b881.workers.dev}"
IPFS_URL="${IPFS_URL:-http://127.0.0.1:8094}"
export PUBLIC_BASE IPFS_URL
python3 "$ROOT/tools/build-artifact-registry.py" \
  --root "$ROOT" \
  --assets "$ROOT/cloudflare/assets" \
  --public-base "$PUBLIC_BASE"

python3 "$ROOT/tools/build-deployment-report.py" \
  --assets "$ROOT/cloudflare/assets" \
  --public-base "$PUBLIC_BASE"

python3 "$ROOT/tools/build-pages-site.py" \
  --root "$ROOT" \
  --public-base "$PUBLIC_BASE"

PAGES="$ROOT/publish/work/ipfs-public-pages-site"
cp "$PAGES/index.html" "$ROOT/cloudflare/assets/selfhost.html"
cp "$PAGES/selfhost.js" "$ROOT/cloudflare/assets/selfhost.js"
cp "$PAGES/selfhost-data.json" "$ROOT/cloudflare/assets/selfhost-data.json"
cp "$PAGES/repo-manager.html" "$ROOT/cloudflare/assets/repo-manager.html"
cp "$PAGES/REPO_MANAGER.md" "$ROOT/cloudflare/assets/REPO_MANAGER.md"
rm -rf "$ROOT/cloudflare/assets/selfhost-files"
cp -R "$PAGES/selfhost-files" "$ROOT/cloudflare/assets/selfhost-files"

rm -rf "$ROOT/cloudflare/assets/paste-tiles" "$ROOT/cloudflare/assets/paste-tiles.json"
if [ -d "$ROOT/publish/paste-tiles" ]; then
  mkdir -p "$ROOT/cloudflare/assets/paste-tiles"
  for tile_dir in "$ROOT"/publish/paste-tiles/*/; do
    [ -f "$tile_dir/index.html" ] || continue
    slug=$(basename "$tile_dir")
    mkdir -p "$ROOT/cloudflare/assets/paste-tiles/$slug"
    for name in index.html report.md tile.json; do
      [ -f "$tile_dir/$name" ] && cp "$tile_dir/$name" "$ROOT/cloudflare/assets/paste-tiles/$slug/$name"
    done
  done
  [ -f "$PAGES/tiles.json" ] && cp "$PAGES/tiles.json" "$ROOT/cloudflare/assets/paste-tiles.json"
  [ -f "$PAGES/tiles/index.html" ] && cp "$PAGES/tiles/index.html" "$ROOT/cloudflare/assets/paste-tiles/index.html"
fi

echo "staged cloudflare/assets/: chat.html chat.js ipfs-core.wasm ($(stat -c %s assets/ipfs-core.wasm) bytes) + selfhost board + repo-manager page + artifact registry + report.html + paste tiles; refreshed publish/work/ipfs-public-pages-site" >&2
