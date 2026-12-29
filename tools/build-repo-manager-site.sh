#!/usr/bin/env bash
# Build the standalone repo manager Cloudflare Pages site.
#   tools/build-repo-manager-site.sh [out-dir]
# Default out-dir: publish/work/repo-manager-pages-site
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
OUT=${1:-$ROOT/publish/work/repo-manager-pages-site}

rm -rf "$OUT"
mkdir -p "$OUT"
cp "$ROOT/assets/repo-manager.html" "$OUT/index.html"
cp "$ROOT/docs/REPO_MANAGER.md" "$OUT/REPO_MANAGER.md"
cp "$ROOT/deploy/zos-repo-manager.manifest.json" "$OUT/zos-repo-manager.manifest.json"

shopt -s nullglob
for crate in "$ROOT"/publish/zos-repo-manager-*.crate; do
  cp "$crate" "$OUT/"
done
if [ -f "$ROOT/publish/zos-repo-manager-latest.json" ]; then
  cp "$ROOT/publish/zos-repo-manager-latest.json" "$OUT/"
fi

echo "built repo manager pages site: $OUT" >&2
ls -1 "$OUT" >&2
