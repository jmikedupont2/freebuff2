#!/usr/bin/env bash
# rebuild-all-packages.sh — rebuild every freebuff2 flake target from a clean
# git archive of HEAD (a plain source tree with no .git) and collect all ELF
# and wasm packages, plus SHA256SUMS.
#
#   tools/rebuild-all-packages.sh [OUT_DIR]     # default: rebuild-packages
#
# OUT_DIR gets:
#   src/             plain source tree (git archive HEAD)
#   paths.txt        target=nix-store-path for all 19 targets
#   elf/             ELF binaries and .so plugins (14)
#   wasm/            wasm plugins (10)
#   SHA256SUMS       sha256 of every package
#
# Env: TARGETS (override the target list), NIX_BUILD_ARGS (extra nix flags).
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

OUT=${1:-rebuild-packages}
TARGETS=${TARGETS:-"freebuff2-iso freebuff2-chroot freebuff2-wasm freebuff2-site-data freebuff2-zos-plugins freebuff2-site-assets zos-nora zos-ipfs-public zos-bootstrap zos-pipelight zos-diagonalize zos-plantuml zos-repo-manager ipfs-core zos-pgvector zos-disk-usage zos-disk-usage-wasm cf-deploy cf-deploy-wasm"}
NIX_BUILD_ARGS=${NIX_BUILD_ARGS:-}

say() { printf '[rebuild-all] %s\n' "$*" >&2; }

rm -rf "$OUT"
mkdir -p "$OUT/src" "$OUT/elf" "$OUT/wasm"
say "source tree: git archive HEAD -> $OUT/src"
git archive HEAD | tar -x -C "$OUT/src"
[ -f "$OUT/src/flake.nix" ] || { say "ERROR: no flake.nix in source tree"; exit 1; }

: > "$OUT/paths.txt"
for target in $TARGETS; do
  say "nix build $target"
  # shellcheck disable=SC2086
  out=$(nix build --no-link --print-out-paths $NIX_BUILD_ARGS "path:$OUT/src#$target")
  out=$(printf '%s\n' "$out" | tail -1)
  printf '%s=%s\n' "$target" "$out" >> "$OUT/paths.txt"
done

# Collect outputs like tools/in-distro-build.sh does.
while IFS='=' read -r name path; do
  [ -n "$path" ] && [ -e "$path" ] || continue
  case "$name" in freebuff2-iso|freebuff2-chroot) continue ;; esac
  for dir in lib bin; do
    [ -d "$path/$dir" ] || continue
    for f in "$path/$dir"/*; do
      [ -f "$f" ] || continue
      if [ "$dir" = bin ] && [ ! -x "$f" ]; then continue; fi
      cp -fL "$f" "$OUT/elf/$(basename "$f")"
    done
  done
  if [ -d "$path/share/freebuff2/wasm" ]; then
    for f in "$path/share/freebuff2/wasm"/*.wasm; do
      [ -f "$f" ] || continue
      cp -fL "$f" "$OUT/wasm/$(basename "$f")"
    done
  fi
done < "$OUT/paths.txt"
chmod -R u+w "$OUT/elf" "$OUT/wasm" 2>/dev/null || true

(cd "$OUT" && sha256sum elf/* wasm/* > SHA256SUMS)
say "collected $(find "$OUT/elf" -maxdepth 1 -type f | wc -l) ELF and $(find "$OUT/wasm" -maxdepth 1 -type f | wc -l) wasm packages in $OUT"
