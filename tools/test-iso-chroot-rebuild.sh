#!/usr/bin/env bash
# test-iso-chroot-rebuild.sh — phase 2 of the three-phase bootstrap.
#
# Take the Nix-built live ISO, extract its initramfs + live tools squashfs
# into a rootfs, chroot into it, and rebuild the freebuff2 flake inside that
# rootfs on top of the ISO. All tools used by the rebuild (Nix, rustc, cargo,
# wasm-ld, C toolchain, make, git, python3) are in the distro.
#
#   tools/test-iso-chroot-rebuild.sh [iso-path]
#
# Env: ISO (default: nix build .#freebuff2-iso),
#      ROOT_BASE (default /tmp/freebuff2-iso-chroot),
#      OUT_DIR (default publish/three-phase/phase2),
#      REPO_SOURCE_TAR (replace /develop with this published source archive),
#      IN_DISTRO_TARGETS (limit the target list, default all),
#      KEEP_ROOTFS=1 to keep the extracted rootfs after success.
set -euo pipefail

REPO=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$REPO"
OUT_DIR=${OUT_DIR:-$REPO/publish/three-phase/phase2}
ROOT_BASE=${ROOT_BASE:-/tmp/freebuff2-iso-chroot}
KEEP_ROOTFS=${KEEP_ROOTFS:-0}

say() { printf '[iso-chroot] %s\n' "$*" >&2; }
die() { say "ERROR: $*"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "missing host tool: $1"; }
for t in gzip cpio unsquashfs bash sha256sum; do need "$t"; done

if [ "${1:-}" != "" ]; then
  ISO=$1
else
  say "building ISO with Nix: .#freebuff2-iso"
  ISO=$(nix build --no-link --print-out-paths .#freebuff2-iso | tail -1)
fi
[ -f "$ISO" ] || die "ISO not found: $ISO"
say "ISO: $ISO ($(stat -c %s "$ISO") bytes)"

XORRISO=$(command -v xorriso || true)
if [ -z "$XORRISO" ]; then
  XORRISO=$(ls /nix/store/*-xorriso-*/bin/xorriso /nix/store/*-libisoburn-*/bin/xorriso 2>/dev/null | head -1 || true)
fi
if [ -z "$XORRISO" ] && [ -x "$(nix eval --raw nixpkgs#xorriso.outPath 2>/dev/null || true)/bin/xorriso" ]; then
  XORRISO="$(nix eval --raw nixpkgs#xorriso.outPath)/bin/xorriso"
fi
[ -n "$XORRISO" ] && [ -x "$XORRISO" ] || die "xorriso not found"

mkdir -p "$ROOT_BASE" "$OUT_DIR"
WORK=$(mktemp -d "$ROOT_BASE/run.XXXXXX")
ROOT=$WORK/rootfs
LOG=$OUT_DIR/in-distro-build.log
mkdir -p "$ROOT"

cleanup() {
  for d in proc sys dev/pts dev/shm dev; do
    sudo -n umount -l "$ROOT/$d" 2>/dev/null || true
  done
  if [ "$KEEP_ROOTFS" = "1" ]; then
    say "kept rootfs: $ROOT"
  else
    sudo -n rm -rf "$WORK" 2>/dev/null || true
  fi
}
trap cleanup EXIT

say "extracting initrd + tools.squashfs from ISO"
"$XORRISO" -osirrox on -indev "$ISO" \
  -extract /boot/initrd.img "$WORK/initrd.img" \
  -extract /tools.squashfs "$WORK/tools.squashfs" >/dev/null
[ -f "$WORK/initrd.img" ] || die "initrd.img not extracted"
[ -f "$WORK/tools.squashfs" ] || die "tools.squashfs not extracted"

say "unpacking initramfs into rootfs"
( cd "$ROOT" && gzip -dc "$WORK/initrd.img" | cpio -idm --quiet )
say "unpacking live tools squashfs into rootfs"
unsquashfs -q -d "$WORK/tools-root" "$WORK/tools.squashfs" >/dev/null
# Root can merge over the read-only 0444/0555 Nix store files from initrd.
sudo -n cp -a "$WORK/tools-root/." "$ROOT/"
sudo -n chmod -R u+w "$ROOT/develop" "$ROOT/usr" "$ROOT/etc" 2>/dev/null || true
# Free the extracted archives and duplicate tools tree before the chroot build.
rm -f "$WORK/initrd.img" "$WORK/tools.squashfs"
sudo -n rm -rf "$WORK/tools-root"

if [ -n "${REPO_SOURCE_TAR:-}" ]; then
  [ -f "$REPO_SOURCE_TAR" ] || die "REPO_SOURCE_TAR missing: $REPO_SOURCE_TAR"
  say "replacing /develop with published source: $REPO_SOURCE_TAR"
  rm -rf "$ROOT/develop"
  mkdir -p "$WORK/pubsrc"
  tar -xf "$REPO_SOURCE_TAR" -C "$WORK/pubsrc"
  mkdir -p "$ROOT/develop"
  src_dir=$(find "$WORK/pubsrc" -mindepth 1 -maxdepth 1 -type d | head -1)
  if [ -n "$src_dir" ]; then
    cp -a "$src_dir/." "$ROOT/develop/"
  else
    cp -a "$WORK/pubsrc/." "$ROOT/develop/"
  fi
  chmod -R u+w "$ROOT/develop"
fi

# The chroot needs DNS for Nix fetches (live ISO gets this from DHCP).
if [ -f /etc/resolv.conf ]; then
  cp /etc/resolv.conf "$ROOT/etc/resolv.conf"
fi
[ -f "$ROOT/etc/hosts" ] || printf '127.0.0.1 localhost\n' > "$ROOT/etc/hosts"
mkdir -p "$ROOT/out" "$ROOT/tmp" "$ROOT/proc" "$ROOT/sys" "$ROOT/dev" \
         "$ROOT/nix/var/nix/db" "$ROOT/nix/var/nix/profiles" "$ROOT/nix/var/nix/gcroots"
chmod 1777 "$ROOT/out" "$ROOT/tmp"
[ -x "$ROOT/bin/sh" ] || die "rootfs has no /bin/sh"
[ -f "$ROOT/bootstrap/in-distro-build.sh" ] || die "rootfs has no /bootstrap/in-distro-build.sh"
[ -f "$ROOT/develop/flake.nix" ] || die "rootfs has no /develop/flake.nix"

say "mounting pseudo filesystems for chroot"
mkdir -p "$ROOT/dev/pts" "$ROOT/dev/shm"
sudo -n mount --bind /proc "$ROOT/proc"
sudo -n mount --bind /sys "$ROOT/sys"
sudo -n mount --bind /dev "$ROOT/dev"
sudo -n mount -t devpts devpts "$ROOT/dev/pts" 2>/dev/null || true
sudo -n mount -t tmpfs tmpfs "$ROOT/dev/shm" 2>/dev/null || true

say "running /bootstrap/in-distro-build.sh inside chroot"
set +e
sudo -n env IN_DISTRO_TARGETS="${IN_DISTRO_TARGETS:-}" \
  chroot "$ROOT" /bin/sh /bootstrap/in-distro-build.sh /develop /out \
  2>&1 | tee "$LOG"
rc=${PIPESTATUS[0]}
set -e
if [ "$rc" != "0" ]; then
  die "in-chroot build failed (see $LOG)"
fi

[ -f "$ROOT/out/paths.txt" ] || die "in-chroot build produced no /out/paths.txt"
rm -rf "$OUT_DIR/elf" "$OUT_DIR/wasm"
mkdir -p "$OUT_DIR/elf" "$OUT_DIR/wasm"
cp -a "$ROOT/out/." "$OUT_DIR/"
chmod -R u+w "$OUT_DIR/elf" "$OUT_DIR/wasm" 2>/dev/null || true
printf '%s\n' "$ISO" > "$OUT_DIR/iso.txt"
say "collected phase-2 outputs in $OUT_DIR"
say "ELF files: $(find "$OUT_DIR/elf" -maxdepth 1 -type f | wc -l), wasm files: $(find "$OUT_DIR/wasm" -maxdepth 1 -type f | wc -l)"
