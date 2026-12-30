#!/usr/bin/env bash
# bootstrap-three-phase.sh — the three-phase bootstrap of freebuff2.
#
#   tools/bootstrap-three-phase.sh all       # phase1 -> phase2 -> phase3
#   tools/bootstrap-three-phase.sh phase1    # Nix build on the host
#   tools/bootstrap-three-phase.sh phase2    # rebuild the flake inside ISO chroot
#   tools/bootstrap-three-phase.sh phase3    # publish to IPFS/Nora, rebuild from it
#
# Phase 1: build all Nix outputs (ISO, chroot, wasm, native ELF plugins) on
#          the host. The ISO carries the build toolchain and repo source.
# Phase 2: extract the ISO initramfs + live tools squashfs into a rootfs,
#          chroot in, and run the in-distro Nix rebuild of the same flake.
# Phase 3: publish the source/package to IPFS + Nora, rebuild the ELF/wasm
#          outputs on top of the ISO, then rebuild again from the published
#          source archive downloaded from IPFS.
#
# Env: OUT_ROOT (default publish/three-phase),
#      IN_DISTRO_TARGETS (limit phase-2/3 targets),
#      SKIP_PUBLISH=1 (phase 3: only rebuild from local TARBALL, no network).
set -euo pipefail

REPO=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$REPO"
OUT_ROOT=${OUT_ROOT:-$REPO/publish/three-phase}
VERSION=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -1)
[ -n "$VERSION" ] || VERSION=0.1.0
PHASE=${1:-all}
say() { printf '[three-phase] %s\n' "$*" >&2; }
die() { say "ERROR: $*"; exit 1; }

TARGETS="freebuff2-iso freebuff2-chroot freebuff2-wasm freebuff2-site-data freebuff2-zos-plugins freebuff2-site-assets zos-nora zos-ipfs-public zos-bootstrap zos-pipelight zos-diagonalize zos-plantuml zos-repo-manager ipfs-core zos-bootstrap zos-pgvector zos-disk-usage zos-disk-usage-wasm cf-deploy cf-deploy-wasm"

phase1() {
  local out="$OUT_ROOT/phase1"
  mkdir -p "$out"
  say "phase 1: Nix build on host"
  : > "$out/paths.txt"
  for target in $TARGETS; do
    say "  nix build .#$target"
    path=$(nix build --no-link --print-out-paths ".#$target" | tail -1)
    printf '%s=%s\n' "$target" "$path" >> "$out/paths.txt"
    say "    $target -> $path"
  done
  local iso
  iso=$(sed -n 's/^freebuff2-iso=//p' "$out/paths.txt" | head -1)
  [ -f "$iso" ] || die "phase 1 did not produce an ISO"
  printf '%s\n' "$iso" > "$out/iso.txt"
  say "phase 1 done: $iso"
}

phase2() {
  local out="$OUT_ROOT/phase2"
  local iso="${ISO:-}"
  if [ -z "$iso" ] && [ -f "$OUT_ROOT/phase1/iso.txt" ]; then
    iso=$(cat "$OUT_ROOT/phase1/iso.txt")
  fi
  say "phase 2: rebuild flake inside chroot on top of ISO"
  if [ -n "$iso" ]; then
    ISO="$iso" OUT_DIR="$out" "$REPO/tools/test-iso-chroot-rebuild.sh" "$iso"
  else
    OUT_DIR="$out" "$REPO/tools/test-iso-chroot-rebuild.sh"
  fi
  say "phase 2 done: $out"
}

phase3() {
  local out="$OUT_ROOT/phase3"
  local iso="${ISO:-}"
  if [ -z "$iso" ] && [ -f "$OUT_ROOT/phase1/iso.txt" ]; then
    iso=$(cat "$OUT_ROOT/phase1/iso.txt")
  fi
  [ -n "$iso" ] || die "phase 3 needs the phase-1 ISO (run phase1 first or set ISO=)"
  mkdir -p "$out/published"

  local tarball=""
  if [ "${SKIP_PUBLISH:-0}" != "1" ]; then
    say "phase 3: publish source + crate to IPFS and Nora"
    "$REPO/tools/publish-public.sh" ipfs nora
    tarball="$REPO/publish/freebuff2-${VERSION}.tar.gz"
    [ -f "$tarball" ] || die "publish-public.sh did not produce $tarball"
    say "publishing phase-2 ELF + wasm outputs to IPFS"
    local ipfs_url=${IPFS_URL:-http://127.0.0.1:8094}
    : > "$out/ipfs-artifacts.tsv"
    for f in "$OUT_ROOT/phase2/elf"/* "$OUT_ROOT/phase2/wasm"/*; do
      [ -f "$f" ] || continue
      ans=$(curl -fsS -m 300 -X POST --data-binary @"$f" "$ipfs_url/api/ipfs/add") \
        || die "ipfs add failed for $f"
      cid=$(printf '%s' "$ans" | jq -r '.cid // .Cid // .Hash // empty')
      [ -n "$cid" ] || die "ipfs add returned no cid for $f: $ans"
      printf '%s\t%s\t%s\n' "$(basename "$f")" "$cid" "$(sha256sum "$f" | cut -d' ' -f1)" >> "$out/ipfs-artifacts.tsv"
    done
    # Download the published source archive from the public IPFS URL.
    url=$(jq -r --arg n "freebuff2-${VERSION}.tar.gz" '.files[] | select(.name==$n) | .url' "$REPO/publish/latest.json" | head -1)
    [ -n "$url" ] && [ "$url" != "null" ] || die "no source URL in publish/latest.json"
    local pub="$out/published/freebuff2-${VERSION}.tar.gz"
    say "downloading published source: $url"
    curl -fsS -m 300 "$url" -o "$pub"
    [ "$(sha256sum "$pub" | cut -d' ' -f1)" = "$(sha256sum "$tarball" | cut -d' ' -f1)" ] \
      || die "published source SHA does not match local archive"
    tarball="$pub"
  else
    say "phase 3: SKIP_PUBLISH=1, rebuilding from local source archive"
    tarball=$(ls -t "$OUT_ROOT"/phase2/../phase1/freebuff2-*.tar.gz "$REPO"/publish/freebuff2-${VERSION}.tar.gz 2>/dev/null | head -1 || true)
    [ -n "$tarball" ] || die "no local source archive; run without SKIP_PUBLISH"
  fi

  say "phase 3: rebuild inside chroot on top of ISO from published source"
  REPO_SOURCE_TAR="$tarball" OUT_DIR="$out" "$REPO/tools/test-iso-chroot-rebuild.sh" "$iso"
  say "phase 3 done: $out"
}

case "$PHASE" in
  phase1) phase1 ;;
  phase2) phase2 ;;
  phase3) phase3 ;;
  all) phase1; phase2; phase3 ;;
  *) die "usage: $0 [all|phase1|phase2|phase3]" ;;
esac
