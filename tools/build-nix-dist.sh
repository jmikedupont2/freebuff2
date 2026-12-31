#!/usr/bin/env bash
# build-nix-dist.sh — build every freebuff2 output from scratch with Nix.
#
#   tools/build-nix-dist.sh [outdir]     # default: dist
#
# One flake evaluation, one `nix build` per target: the native Rust crates
# (each with its own cargo test run in the sandbox), the wasm32 plugins, the
# nix-built site data and zos plugin set, the NixOS chroot closure and the
# bootstrap ISO. Outputs are copied into a flat dist/ tree the publish and
# deploy steps consume:
#
#   dist/freebuff2-distribution.iso   dist/paths.txt   dist/SHA256SUMS
#   dist/native/*.so  dist/wasm/*.wasm  dist/chroot/  dist/freebuff2-{site-data,zos-plugins,site-assets}/
#
# Env: TARGETS (override the target list), NIX_BUILD_ARGS (extra nix flags).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

DIST=${1:-dist}
TARGETS=${TARGETS:-"freebuff2-iso freebuff2-chroot freebuff2-wasm freebuff2-site-data freebuff2-zos-plugins freebuff2-site-assets zos-nora zos-ipfs-public zos-bootstrap zos-pipelight zos-diagonalize zos-plantuml zos-repo-manager ipfs-core zos-pgvector zos-disk-usage zos-disk-usage-wasm cf-deploy cf-deploy-wasm"}
NIX_BUILD_ARGS=${NIX_BUILD_ARGS:-}

say() { printf '[build-nix] %s\n' "$*" >&2; }

mkdir -p "$DIST/native" "$DIST/wasm" "$DIST/chroot"
: > "$DIST/paths.txt"

for p in $TARGETS; do
  say "nix build .#$p"
  # shellcheck disable=SC2086
  out=$(nix build --no-link --print-out-paths $NIX_BUILD_ARGS ".#$p" | tail -1)
  printf '%s=%s\n' "$p" "$out" >> "$DIST/paths.txt"
  say "  $p -> $out"
done

while IFS='=' read -r p out; do
  case "$p" in
    freebuff2-iso)
      cp "$out" "$DIST/freebuff2-distribution.iso" ;;
    freebuff2-wasm)
      cp -fL "$out/share/freebuff2/wasm/"*.wasm "$DIST/wasm/"
      cp -f "$out/share/freebuff2/wasm/index.html" "$DIST/wasm/"
      [ -f assets/nora-wasm-status.html ] && cp -f assets/nora-wasm-status.html "$DIST/wasm/" || true ;;
    freebuff2-chroot)
      cp -rfL "$out/." "$DIST/chroot/" ;;
    freebuff2-site-data|freebuff2-zos-plugins|freebuff2-site-assets)
      cp -rfL "$out" "$DIST/$p" ;;
    *-wasm)
      cp -fL "$out/share/freebuff2/wasm/"*.wasm "$DIST/wasm/" ;;
    cf-deploy)
      cp -fL "$out/lib/"*.so "$DIST/native/"
      if [ -x "$out/bin/cf-deploy" ]; then cp -fL "$out/bin/cf-deploy" "$DIST/native/"; fi ;;
    zos-disk-usage)
      cp -fL "$out/lib/"*.so "$DIST/native/"
      if [ -x "$out/bin/zos-disk-usage" ]; then cp -fL "$out/bin/zos-disk-usage" "$DIST/native/"; fi ;;
    *)
      cp -fL "$out/lib/"*.so "$DIST/native/" ;;
  esac
done < "$DIST/paths.txt"

# Checksum whatever the target list produced (TARGETS=… subsets skip the ISO).
checksums=()
[ -f "$DIST/freebuff2-distribution.iso" ] && checksums+=("$DIST/freebuff2-distribution.iso")
for d in "$DIST"/native/*.so "$DIST"/wasm/*.wasm; do
  [ -f "$d" ] && checksums+=("$d")
done
if [ ${#checksums[@]} -gt 0 ]; then
  sha256sum "${checksums[@]}" > "$DIST/SHA256SUMS"
fi
say "built $(wc -l < "$DIST/paths.txt") targets into $DIST"
ls -lh "$DIST" "$DIST/native" "$DIST/wasm" "$DIST/chroot" | head -80
