#!/usr/bin/env bash
# bootstrap-three-phase.sh — the three-phase bootstrap of freebuff2.
#
#   tools/bootstrap-three-phase.sh all       # phase1 -> phase2 -> phase3
#   tools/bootstrap-three-phase.sh phase1    # Nix build on the host
#   tools/bootstrap-three-phase.sh phase2    # rebuild the flake inside ISO chroot
#   tools/bootstrap-three-phase.sh phase3    # publish to IPFS/Nora, rebuild from it
#   tools/bootstrap-three-phase.sh status    # show phase state and next phase
#   tools/bootstrap-three-phase.sh doctor    # check scripts, tools and phase-1 ISO
#
# The same phases are managed by the `zos bootstrap` command:
#   zos bootstrap status|phase1|phase2|phase3|all|doctor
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

TARGETS="freebuff2-iso freebuff2-chroot freebuff2-wasm freebuff2-site-data freebuff2-zos-plugins freebuff2-site-assets zos-nora zos-ipfs-public zos-bootstrap zos-pipelight zos-diagonalize zos-plantuml zos-repo-manager ipfs-core zos-pgvector zos-disk-usage zos-disk-usage-wasm cf-deploy cf-deploy-wasm"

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
    if [ -n "${SOURCE_TAR:-}" ]; then
      tarball=$SOURCE_TAR
    else
      tarball="$out/published/freebuff2-${VERSION}.tar.gz"
      say "  creating source archive from HEAD: $tarball"
      git archive --format=tar --prefix="freebuff2-${VERSION}/" HEAD | gzip -n -9 > "$tarball"
    fi
    [ -f "$tarball" ] || die "no local source archive; run without SKIP_PUBLISH or set SOURCE_TAR"
  fi

  say "phase 3: rebuild inside chroot on top of ISO from published source"
  REPO_SOURCE_TAR="$tarball" OUT_DIR="$out" "$REPO/tools/test-iso-chroot-rebuild.sh" "$iso"
  say "phase 3 done: $out"
}

count_files() {
  if [ -d "$1" ]; then
    find "$1" -maxdepth 1 -type f | wc -l
  else
    echo 0
  fi
}

path_lines() {
  if [ -f "$1" ]; then
    awk '/=/{n++} END{print n+0}' "$1"
  else
    echo 0
  fi
}

line_count() {
  if [ -f "$1" ]; then
    awk 'NF{n++} END{print n+0}' "$1"
  else
    echo 0
  fi
}

status() {
  local p1=0 p2=0 p3=0
  printf 'repo: %s (version %s)\nout: %s\n' "$REPO" "$VERSION" "$OUT_ROOT"
  local name dir paths elf wasm ipfs iso iso_state state line
  for name in phase1 phase2 phase3; do
    dir="$OUT_ROOT/$name"
    if [ ! -d "$dir" ]; then
      printf '%-7s %-11s\n' "$name" "not started"
      continue
    fi
    paths=$(path_lines "$dir/paths.txt")
    elf=$(count_files "$dir/elf")
    wasm=$(count_files "$dir/wasm")
    ipfs=$(line_count "$dir/ipfs-artifacts.tsv")
    iso=""
    iso_state=""
    if [ -f "$dir/iso.txt" ]; then
      iso=$(cat "$dir/iso.txt")
      if [ -f "$iso" ]; then iso_state=ok; else iso_state=missing; fi
    fi
    state=partial
    if [ "$name" = phase1 ] && [ -n "$iso" ] && [ -f "$iso" ]; then
      state=done
      p1=1
    elif [ "$name" != phase1 ] && [ "$paths" -gt 0 ] && [ $((elf + wasm)) -gt 0 ]; then
      state=done
      if [ "$name" = phase2 ]; then p2=1; else p3=1; fi
    fi
    line=$(printf '%-7s %-11s outputs=%s' "$name" "$state" "$paths")
    if [ "$name" != phase1 ]; then
      line="$line elf=$elf wasm=$wasm"
    fi
    if [ "$ipfs" -gt 0 ]; then
      line="$line ipfs-artifacts=$ipfs"
    fi
    if [ -n "$iso" ]; then
      line="$line iso=$iso ($iso_state)"
    fi
    printf '%s\n' "$line"
  done
  if [ -f "$OUT_ROOT/phase3/ipfs-artifacts.tsv" ] && [ -f "$REPO/publish/latest.json" ]; then
    printf 'published source: %s\n' \
      "$(jq -r --arg n "freebuff2-${VERSION}.tar.gz" '.files[] | select(.name==$n) | .cid + " " + .url' "$REPO/publish/latest.json" 2>/dev/null | head -1)"
  fi
  if [ "$p1" = 1 ] && [ "$p2" = 1 ] && [ "$p3" = 1 ]; then
    printf 'next: complete\n'
  elif [ "$p1" = 1 ] && [ "$p2" = 1 ]; then
    printf 'next: phase3\n'
  elif [ "$p1" = 1 ]; then
    printf 'next: phase2\n'
  else
    printf 'next: phase1\n'
  fi
}

doctor() {
  local fail=0 file cmd iso
  for file in tools/bootstrap-three-phase.sh tools/test-iso-chroot-rebuild.sh tools/in-distro-build.sh tools/publish-public.sh; do
    if [ -f "$REPO/$file" ]; then
      printf 'ok   %s\n' "$file"
    else
      printf 'FAIL %s\n' "$file"
      fail=1
    fi
  done
  for cmd in bash nix curl jq; do
    if command -v "$cmd" >/dev/null 2>&1; then
      printf 'ok   command %s\n' "$cmd"
    else
      printf 'FAIL command %s\n' "$cmd"
      fail=1
    fi
  done
  if [ -f "$OUT_ROOT/phase1/iso.txt" ]; then
    iso=$(cat "$OUT_ROOT/phase1/iso.txt")
    if [ -f "$iso" ]; then
      printf 'ok   phase1-iso %s\n' "$iso"
    else
      printf 'FAIL phase1-iso %s (missing)\n' "$iso"
      fail=1
    fi
  else
    printf 'info phase1-iso (not built yet; phase1 builds it)\n'
  fi
  return "$fail"
}

case "$PHASE" in
  phase1) phase1 ;;
  phase2) phase2 ;;
  phase3) phase3 ;;
  all) phase1; phase2; phase3 ;;
  status) status ;;
  doctor) doctor ;;
  *) die "usage: $0 [all|phase1|phase2|phase3|status|doctor]" ;;
esac
