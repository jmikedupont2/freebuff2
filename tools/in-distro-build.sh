#!/bin/sh
# in-distro-build.sh — rebuild the freebuff2 flake inside the distribution
# chroot (on top of the live ISO rootfs). All tools used here are in the
# distro: Nix, Rust/Cargo, wasm-ld/lld, the C toolchain, make, git, python3.
#
#   /bootstrap/in-distro-build.sh [repo-dir] [out-dir]
#
# Defaults: repo=/develop out=/out
# Targets can be limited with IN_DISTRO_TARGETS="freebuff2-wasm zos-nora".
set -eu

REPO=${1:-/develop}
OUT=${2:-/out}
TARGETS=${IN_DISTRO_TARGETS:-"freebuff2-iso freebuff2-chroot freebuff2-wasm freebuff2-site-data freebuff2-zos-plugins freebuff2-site-assets zos-nora zos-ipfs-public zos-bootstrap zos-pipelight zos-diagonalize zos-plantuml zos-repo-manager ipfs-core zos-pgvector zos-disk-usage zos-disk-usage-wasm cf-deploy cf-deploy-wasm"}

log() { printf '[in-distro] %s\n' "$*"; }
die() { printf '[in-distro] ERROR: %s\n' "$*" >&2; exit 1; }

. /bootstrap/env.sh
export PATH="/bootstrap/bin:/usr/bin:/bin:$PATH"
export HOME=${HOME:-/root}
export NIX_CONFIG="experimental-features = nix-command flakes
sandbox = false
build-users-group = nixbld"
export TMPDIR=/tmp

[ -d "$REPO" ] || die "repo dir missing: $REPO"
[ -f "$REPO/flake.nix" ] || die "no flake.nix in $REPO"
command -v nix >/dev/null 2>&1 || die "nix not found on PATH"
command -v cargo >/dev/null 2>&1 || die "cargo not found on PATH"
command -v rustc >/dev/null 2>&1 || die "rustc not found on PATH"
command -v git >/dev/null 2>&1 || die "git not found on PATH"

mkdir -p /nix/store /nix/var/nix/db /nix/var/nix/profiles /nix/var/nix/gcroots \
         /tmp "$OUT" /var/empty
chmod 1777 /tmp "$OUT" 2>/dev/null || true

# Nix builders run as unprivileged nixbld users; without that an unsandboxed
# builder leaves /homeless-shelter behind and the next derivation refuses.
if ! grep -q '^nixbld:' /etc/group 2>/dev/null; then
  printf 'nixbld:x:3000:nixbld1,nixbld2,nixbld3,nixbld4,nixbld5,nixbld6,nixbld7,nixbld8\n' >> /etc/group
fi
for i in 1 2 3 4 5 6 7 8; do
  if ! grep -q "^nixbld$i:" /etc/passwd 2>/dev/null; then
    printf 'nixbld%s:x:300%s:3000:Nix build user %s:/var/empty:/sbin/nologin\n' "$i" "$i" "$i" >> /etc/passwd
  fi
done
if ! touch /nix/store/.freebuff2-writable 2>/dev/null; then
  die "/nix/store is not writable; cannot rebuild inside this rootfs"
fi
rm -f /nix/store/.freebuff2-writable

if command -v nix-store >/dev/null 2>&1 && [ ! -f /nix/var/nix/db/db.sqlite ]; then
  log "initializing local Nix store database"
  nix-store --init || die "nix-store --init failed"
fi
# Without sandboxing Nix insists the build HOME does not already exist.
rm -rf /homeless-shelter 2>/dev/null || true

log "repo=$REPO out=$OUT"
log "nix=$(command -v nix) $(nix --version 2>/dev/null || true)"
log "rustc=$(command -v rustc)"
log "cargo=$(command -v cargo)"

work=$(mktemp -d /tmp/in-distro.XXXXXX)
cleanup() { rm -rf "$work"; }
trap cleanup EXIT
: > "$work/paths.txt"

nix_extra=""
# Prefer bundled local inputs when they are present.
if [ -d /bootstrap/inputs/nixpkgs ]; then
  nix_extra="$nix_extra --override-input nixpkgs path:/bootstrap/inputs/nixpkgs"
fi
if [ -d /bootstrap/inputs/rust-overlay ]; then
  nix_extra="$nix_extra --override-input rust-overlay path:/bootstrap/inputs/rust-overlay"
fi
if [ -d /bootstrap/inputs/flake-utils ]; then
  nix_extra="$nix_extra --override-input flake-utils path:/bootstrap/inputs/flake-utils"
fi

failed=0
for target in $TARGETS; do
  rm -rf /homeless-shelter 2>/dev/null || true
  log "nix build $target"
  if out=$(nix build --no-link --print-out-paths --extra-experimental-features 'nix-command flakes' \
        --option sandbox false --option build-users-group nixbld --option connect-timeout 30 \
        --no-write-lock-file $nix_extra "path:$REPO#$target" 2>"$work/$target.log"); then
    out=$(printf '%s\n' "$out" | tail -1)
    printf '%s=%s\n' "$target" "$out" >> "$work/paths.txt"
    log "  $target -> $out"
  else
    tail -30 "$work/$target.log" >&2 || true
    log "  FAILED $target"
    failed=1
  fi
  rm -rf /homeless-shelter 2>/dev/null || true
done

cp "$work/paths.txt" "$OUT/paths.txt"
# Collect the ELF (.so and executables) and wasm outputs into a flat tree.
rm -rf "$OUT/elf" "$OUT/wasm"
mkdir -p "$OUT/elf" "$OUT/wasm"
while IFS='=' read -r name path; do
  [ -n "$path" ] && [ -e "$path" ] || continue
  # Skip the distro/chroot trees: they hold the system toolchain binaries.
  case "$name" in freebuff2-iso|freebuff2-chroot|freebuff2-chroot-*) continue ;; esac
  if [ -d "$path/lib" ]; then
    for f in "$path/lib"/*.so; do
      [ -e "$f" ] || continue
      cp -L "$f" "$OUT/elf/$(basename "$f")"
    done
  fi
  if [ -d "$path/bin" ]; then
    for f in "$path/bin"/*; do
      [ -f "$f" ] || continue
      [ -x "$f" ] || continue
      cp -L "$f" "$OUT/elf/$(basename "$f")"
    done
  fi
  if [ -d "$path/share/freebuff2/wasm" ]; then
    for f in "$path/share/freebuff2/wasm"/*.wasm; do
      [ -e "$f" ] || continue
      cp -L "$f" "$OUT/wasm/$(basename "$f")"
    done
  fi
done < "$OUT/paths.txt"

log "outputs:"
while IFS='=' read -r name path; do
  [ -n "$path" ] && printf '[in-distro]   %s=%s\n' "$name" "$path"
done < "$OUT/paths.txt"

[ "$failed" = 0 ] || die "some targets failed inside the chroot"
log "done"
