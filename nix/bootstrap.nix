# nix/bootstrap.nix — Nix-built, chroot-ready bootstrap root filesystem.
#
# Everything in the bundle comes from Nix outputs: the static rescue shell and
# shells come from pkgsStatic, the seed C compiler/make come from the pinned
# nixpkgs revision, and the bootstrap sources are fetched through Nix.
#
# Build (uses the user's nixpkgs flake registry entry):
#   nix build --impure --no-link --print-out-paths -f nix/bootstrap.nix
#
# The output is a deterministic zstd-compressed tar containing:
#   /bin/busybox              static Nix busybox + applet symlinks
#   /bin/bash                 static Nix bash
#   /nix/store/...            Nix closure for tcc + GNU make (dynamic loader,
#                             glibc headers, libtcc1, etc.)
#   /bootstrap/bin/{tcc,make} seed tool entry points
#   /bootstrap/{bootstrap.sh,verify.sh,env.sh,README}
#   /src/*.tar.*              GNU Mes, TinyCC, coreutils, bash, make, musl,
#                             binutils, glibc, gcc and userland sources
{ version ? "0.1.0"
, pkgs ? import (builtins.getFlake "nixpkgs") { system = "x86_64-linux"; }
}:

let
  busybox = pkgs.pkgsStatic.busybox;
  bashStatic = pkgs.pkgsStatic.bash;
  # pkgs.tinycc.outPath selects the dev output in nixpkgs; pin the compiler
  # output explicitly so /bootstrap/bin/tcc resolves to the real binary.
  tcc = pkgs.tinycc.out;
  make = pkgs.gnumake;

  runtimeRoots = [ busybox bashStatic tcc make ];

  mesSrc = pkgs.fetchurl {
    name = "mes-0.27.1.tar.gz";
    url = "https://ftpmirror.gnu.org/mes/mes-0.27.1.tar.gz";
    hash = "sha256-GDpA6kfqSfih470bnRLmdjdNZNY7x557wa59Zz398l0=";
  };

  storeName = path:
    let
      base = baseNameOf (toString path);
    in
    builtins.substring 33 (builtins.stringLength base) base;

  sourceSpecs = [
    { name = "mes-0.27.1.tar.gz"; src = mesSrc; }
    { name = "tinycc-3dc99db.tar.gz"; src = pkgs.tinycc.src; isDir = true; }
    { src = pkgs.coreutils.src; }
    { src = pkgs.bash.src; }
    { src = pkgs.gnumake.src; }
    { src = pkgs.musl.src; }
    { src = pkgs.patch.src; }
    { src = pkgs.gnutar.src; }
    { src = pkgs.gzip.src; }
    { src = pkgs.gnugrep.src; }
    { src = pkgs.gnused.src; }
    { src = pkgs.gawk.src; }
    { src = pkgs.findutils.src; }
    { src = pkgs.diffutils.src; }
    { src = pkgs.xz.src; }
    { src = pkgs.bzip2.src; }
    { src = pkgs.binutils-unwrapped.src; }
    { src = pkgs.glibc.src; }
    { src = pkgs.gcc14.cc.src; }
  ];

  sources = map (s: s // { name = s.name or (storeName s.src); }) sourceSpecs;

  closureInfo = pkgs.closureInfo { rootPaths = runtimeRoots; };

  sourceList = pkgs.lib.concatStringsSep "\n"
    (map (s: "${s.name}\t${toString s.src}") sources);

  sourcesManifest = pkgs.writeText "BOOTSTRAP-SOURCES.txt" ''
    freebuff2 bootstrap sources (resolved by Nix)
    ============================================
    name<TAB>Nix store path
    ${sourceList}
  '';

  osRelease = pkgs.writeText "os-release" ''
    NAME="freebuff2-bootstrap"
    ID=freebuff2-bootstrap
    VERSION="${version}"
    PRETTY_NAME="freebuff2 bootstrap ${version}"
  '';

  copySources = pkgs.lib.concatMapStringsSep "\n" (s:
    if s.isDir or false then ''
      tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
        -C ${s.src} -cf - . | gzip -n -9 > "$root/src/${s.name}"
    '' else ''
      install -m 644 ${s.src} "$root/src/${s.name}"
    '') sources;
in
pkgs.runCommand "freebuff2-bootstrap-${version}.tar.zst" {
  nativeBuildInputs = with pkgs; [ gnutar zstd coreutils findutils gzip ];
} ''
  set -euo pipefail
  root="$TMPDIR/rootfs"
  rm -rf "$root"
  mkdir -p "$root/bin" "$root/bootstrap/bin" "$root/dev" "$root/etc" \
           "$root/proc" "$root/root" "$root/src" "$root/sys" "$root/tmp" \
           "$root/nix/store"
  chmod 1777 "$root/tmp"

  # Stage0: static Nix busybox as rescue shell, with every applet symlinked.
  install -m 755 ${busybox}/bin/busybox "$root/bin/busybox"
  for applet in $("$root/bin/busybox" --list); do
    case "$applet" in
      busybox|bash) continue ;;
    esac
    if [ ! -e "$root/bin/$applet" ]; then
      ln -s busybox "$root/bin/$applet"
    fi
  done
  ln -sf busybox "$root/bin/sh"
  [ -e "$root/bin/ash" ] || ln -s busybox "$root/bin/ash"

  # Static bash from Nix.
  install -m 755 ${bashStatic}/bin/bash "$root/bin/bash"

  # Nix runtime closure at its original /nix/store paths so the dynamic
  # loader, glibc headers/libc, tcc includes/libtcc1 and gnumake libs resolve
  # inside the chroot without mounting the host store.
  while IFS= read -r p; do
    [ -n "$p" ] || continue
    mkdir -p "$root$(dirname "$p")"
    cp -a "$p" "$root$p"
  done < "${closureInfo}/store-paths"

  # Seed tool entry points (symlinks into the copied closure).
  ln -s ${tcc}/bin/tcc "$root/bootstrap/bin/tcc"
  ln -s ${make}/bin/make "$root/bootstrap/bin/make"

  # Offline bootstrap sources.
  ${copySources}
  install -m 644 ${sourcesManifest} "$root/src/BOOTSTRAP-SOURCES.txt"
  (cd "$root/src" && sha256sum -- * > SHA256SUMS)

  # Chroot scripts and metadata.
  install -m 644 ${./chroot/env.sh} "$root/bootstrap/env.sh"
  install -m 755 ${./chroot/bootstrap.sh} "$root/bootstrap/bootstrap.sh"
  install -m 755 ${./chroot/verify.sh} "$root/bootstrap/verify.sh"
  install -m 644 ${./chroot/README} "$root/bootstrap/README"
  install -m 644 ${osRelease} "$root/etc/os-release"
  echo "freebuff2-bootstrap ${version}" > "$root/etc/freebuff2-bootstrap-version"

  # Deterministic archive, compressed with zstd.
  tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
      -C "$root" -cf - . | zstd -q -T0 -10 -o "$out"
''
