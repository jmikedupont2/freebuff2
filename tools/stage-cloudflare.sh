#!/usr/bin/env bash
# Stage the Rust/WASM browser chat assets into cloudflare/assets/ for
# `wrangler deploy`. The generated copies are ignored by git; source files live
# in assets/ and are built by tools/build-wasm.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [ ! -f assets/ipfs-core.wasm ]; then
  echo "stage-cloudflare: assets/ipfs-core.wasm missing; run tools/build-wasm.sh first" >&2
  exit 1
fi

mkdir -p cloudflare/assets/files
cp assets/chat.html cloudflare/assets/chat.html
cp assets/chat.js cloudflare/assets/chat.js
cp assets/ipfs-core.wasm cloudflare/assets/ipfs-core.wasm
if [ ! -f cloudflare/assets/manifest.json ]; then
  printf '{}\n' > cloudflare/assets/manifest.json
fi
if [ ! -f cloudflare/assets/files/.gitkeep ]; then
  touch cloudflare/assets/files/.gitkeep
fi

echo "staged cloudflare/assets/: chat.html chat.js ipfs-core.wasm ($(stat -c %s assets/ipfs-core.wasm) bytes)"
