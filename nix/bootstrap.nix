# nix/bootstrap.nix — Nix-built, chroot-ready bootstrap root filesystem and
# per-package archives.
#
# Everything in the bundle comes from Nix outputs: the static rescue shell and
# shells come from pkgsStatic, the seed C compiler/make come from the pinned
# nixpkgs revision, and the bootstrap sources are fetched through Nix.
#
# Build the all-in-one chroot rootfs (uses the user's nixpkgs flake registry):
#   nix build --impure --no-link --print-out-paths -f nix/bootstrap.nix
#
# Build the individually encrypted-publishable package directory:
#   nix build --impure --no-link --print-out-paths -f nix/bootstrap.nix \
#     --argstr mode packages
#
# Rootfs layout:
#   /bin/busybox              static Nix busybox + applet symlinks
#   /bin/bash                 static Nix bash
#   /nix/store/...            Nix closure for tcc + GNU make (dynamic loader,
#                             glibc headers, libtcc1, etc.)
#   /bootstrap/bin/{tcc,make} seed tool entry points
#   /bootstrap/{bootstrap.sh,verify.sh,env.sh,README}
#   /src/*.tar.*              GNU Mes, TinyCC, coreutils, bash, make, musl,
#                             binutils, glibc, gcc and userland sources
#
# Package layout ($out/packages):
#   source-<name>             one archive per sourceSpecs entry
#   binary-busybox-static-*.tar.gz
#   binary-bash-static-*.tar.gz
#   binary-tinycc-*.tar.gz    full Nix closure + /bootstrap/bin/tcc
#   binary-gnumake-*.tar.gz   full Nix closure + /bootstrap/bin/make
#   support-bootstrap-chroot-scripts.tar.gz
#   PACKAGES.tsv              kind<TAB>name<TAB>file
{ version ? "0.1.0"
, mode ? "rootfs"
, pkgs ? import (builtins.getFlake "nixpkgs") { system = "x86_64-linux"; }
}:

let
  busybox = pkgs.pkgsStatic.busybox;
  bashStatic = pkgs.pkgsStatic.bash;
  # pkgs.tinycc.outPath selects the dev output in nixpkgs; pin the compiler
  # output explicitly so /bootstrap/bin/tcc resolves to the real binary.
  tcc = pkgs.tinycc.out;
  tccPkg = pkgs.tinycc;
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
  tccClosure = pkgs.closureInfo { rootPaths = [ tcc ]; };
  makeClosure = pkgs.closureInfo { rootPaths = [ make ]; };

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

  binaryPackages = [
    {
      kind = "binary";
      name = "busybox-static-${busybox.version}";
      file = "binary-busybox-static-${busybox.version}.tar.gz";
    }
    {
      kind = "binary";
      name = "bash-static-${bashStatic.version}";
      file = "binary-bash-static-${bashStatic.version}.tar.gz";
    }
    {
      kind = "binary";
      name = "tinycc-${tccPkg.version}";
      file = "binary-tinycc-${tccPkg.version}.tar.gz";
    }
    {
      kind = "binary";
      name = "gnumake-${make.version}";
      file = "binary-gnumake-${make.version}.tar.gz";
    }
    {
      kind = "support";
      name = "bootstrap-chroot-scripts";
      file = "support-bootstrap-chroot-scripts.tar.gz";
    }
  ];

  packageRows =
    map (s: "source\t${s.name}\tsource-${s.name}") sources
    ++ map (p: "${p.kind}\t${p.name}\t${p.file}") binaryPackages;

  packagesIndex = pkgs.writeText "PACKAGES.tsv"
    (pkgs.lib.concatStringsSep "\n" ([ "kind\tname\tfile" ] ++ packageRows) + "\n");

  copyPackageSources = pkgs.lib.concatMapStringsSep "\n" (s:
    if s.isDir or false then ''
      tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
        -C ${s.src} -cf - . | gzip -n -9 > "$pkgsdir/source-${s.name}"
    '' else ''
      install -m 644 ${s.src} "$pkgsdir/source-${s.name}"
    '') sources;

  packages = pkgs.runCommand "freebuff2-bootstrap-packages-${version}" {
    nativeBuildInputs = with pkgs; [ gnutar coreutils findutils gzip ];
  } ''
    set -euo pipefail
    pkgsdir="$out/packages"
    mkdir -p "$pkgsdir"

    # Source packages (one archive per dependency).
    ${copyPackageSources}

    # Binary seed package: static Nix busybox + applet symlinks.
    bbroot="$TMPDIR/busybox"
    mkdir -p "$bbroot/bin"
    install -m 755 ${busybox}/bin/busybox "$bbroot/bin/busybox"
    for applet in $("$bbroot/bin/busybox" --list); do
      case "$applet" in
        busybox|bash) continue ;;
      esac
      if [ ! -e "$bbroot/bin/$applet" ]; then
        ln -s busybox "$bbroot/bin/$applet"
      fi
    done
    ln -sf busybox "$bbroot/bin/sh"
    [ -e "$bbroot/bin/ash" ] || ln -s busybox "$bbroot/bin/ash"
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
      -C "$bbroot" -cf - . | gzip -n -9 > "$pkgsdir/binary-busybox-static-${busybox.version}.tar.gz"

    # Binary seed package: static Nix bash.
    bashroot="$TMPDIR/bash"
    mkdir -p "$bashroot/bin"
    install -m 755 ${bashStatic}/bin/bash "$bashroot/bin/bash"
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
      -C "$bashroot" -cf - . | gzip -n -9 > "$pkgsdir/binary-bash-static-${bashStatic.version}.tar.gz"

    # Binary seed package: TinyCC closure + /bootstrap/bin/tcc symlink.
    tccroot="$TMPDIR/tcc"
    mkdir -p "$tccroot/bootstrap/bin"
    while IFS= read -r p; do
      [ -n "$p" ] || continue
      mkdir -p "$tccroot$(dirname "$p")"
      cp -a "$p" "$tccroot$p"
    done < "${tccClosure}/store-paths"
    ln -s ${tcc}/bin/tcc "$tccroot/bootstrap/bin/tcc"
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
      -C "$tccroot" -cf - . | gzip -n -9 > "$pkgsdir/binary-tinycc-${tccPkg.version}.tar.gz"

    # Binary seed package: GNU make closure + /bootstrap/bin/make symlink.
    makeroot="$TMPDIR/make"
    mkdir -p "$makeroot/bootstrap/bin"
    while IFS= read -r p; do
      [ -n "$p" ] || continue
      mkdir -p "$makeroot$(dirname "$p")"
      cp -a "$p" "$makeroot$p"
    done < "${makeClosure}/store-paths"
    ln -s ${make}/bin/make "$makeroot/bootstrap/bin/make"
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
      -C "$makeroot" -cf - . | gzip -n -9 > "$pkgsdir/binary-gnumake-${make.version}.tar.gz"

    # Support package: chroot scripts and metadata (extract at rootfs root).
    scriptroot="$TMPDIR/scripts"
    mkdir -p "$scriptroot/bootstrap" "$scriptroot/etc"
    install -m 644 ${./chroot/env.sh} "$scriptroot/bootstrap/env.sh"
    install -m 755 ${./chroot/bootstrap.sh} "$scriptroot/bootstrap/bootstrap.sh"
    install -m 755 ${./chroot/verify.sh} "$scriptroot/bootstrap/verify.sh"
    install -m 644 ${./chroot/README} "$scriptroot/bootstrap/README"
    install -m 644 ${osRelease} "$scriptroot/etc/os-release"
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
      -C "$scriptroot" -cf - . | gzip -n -9 > "$pkgsdir/support-bootstrap-chroot-scripts.tar.gz"

    install -m 644 ${packagesIndex} "$pkgsdir/PACKAGES.tsv"
  '';

  rootfs = pkgs.runCommand "freebuff2-bootstrap-${version}.tar.zst" {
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
  '';
in
if mode == "packages" then packages else rootfs
