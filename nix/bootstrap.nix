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
, crates ? {}
, extraTools ? []
}:

let
  lib = pkgs.lib;
  repoSource = import ./repo-source.nix { inherit lib pkgs version; };
  busybox = pkgs.pkgsStatic.busybox;
  bashStatic = pkgs.pkgsStatic.bash;
  # pkgs.tinycc.outPath selects the dev output in nixpkgs; pin the compiler
  # output explicitly so /bootstrap/bin/tcc resolves to the real binary.
  tcc = pkgs.tinycc.out;
  tccPkg = pkgs.tinycc;
  make = pkgs.gnumake;

  runtimeRoots = [ busybox bashStatic tcc make ];

  # Tools exposed inside the live distribution disk only. Keeping these out of
  # runtimeRoots preserves the bootstrap rootfs and package archive derivations.
  binOut = p: p.bin or p;
  postgresWithPgvector = pkgs.postgresql.withPackages (ps: [ ps.pgvector ]);
  zosPgvector = pkgs.rustPlatform.buildRustPackage {
    pname = "zos-pgvector";
    version = "0.1.0";
    src = pkgs.lib.cleanSourceWith {
      src = ../crates/zos-pgvector;
      filter = path: type: baseNameOf path != "target";
    };
    cargoLock.lockFile = ../crates/zos-pgvector/Cargo.lock;
    installPhase = ''
      runHook preInstall
      so=$(find target -path '*/release/libzos_pgvector.so' -type f | head -n 1)
      [ -n "$so" ] || { echo "libzos_pgvector.so not found under target" >&2; exit 1; }
      install -Dm755 "$so" "$out/lib/libzos_pgvector.so"
      runHook postInstall
    '';
  };
  zosPgvectorManifest = pkgs.writeText "zos-pgvector.manifest.json" (builtins.toJSON (
    (builtins.fromJSON (builtins.readFile ../deploy/zos-pgvector.manifest.json)) // {
      binary = "/usr/lib/libzos_pgvector.so";
      source = "/develop/crates/zos-pgvector/src/lib.rs";
      build = "built into the freebuff2 live ISO (Nix rustPlatform.buildRustPackage); source at /develop/crates/zos-pgvector";
    }
  ));
  # The build toolchain is part of the distro: Nix, Rust/Cargo, the wasm
  # linker, C compiler/binutils/make, and the native ELF + wasm crate outputs.
  liveToolPackages = with pkgs; [
    curl jq gitMinimal python3 age sops wrangler nodejs cloudflared opentofu
    openssh rsync openssl gnupg zstd unzip zip file procps iproute2 iputils
    wget kmod
    nix rustc cargo lld stdenv.cc binutils gnumake pkg-config perl
  ] ++ extraTools;
  crateTools = builtins.attrValues crates;
  liveTools = map binOut liveToolPackages ++ crateTools
    ++ [ postgresWithPgvector zosPgvector ];
  liveToolClosure = pkgs.closureInfo { rootPaths = liveTools ++ [ pkgs.cacert ]; };
  liveToolBinDirs = map (p: "${p}/bin") liveTools;

  # kmod is kept in the initramfs so /init can load NIC/CD/squashfs modules
  # before mounting the larger live tools layer from the ISO.
  bootKmodClosure = pkgs.closureInfo { rootPaths = [ pkgs.kmod ]; };
  bootKmodBins = "${binOut pkgs.kmod}/bin";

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
    install -m 755 ${../tools/in-distro-build.sh} "$scriptroot/bootstrap/in-distro-build.sh"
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
             "$root/var" "$root/nix/store" "$root/nix/var/nix/db" \
             "$root/nix/var/nix/profiles" "$root/nix/var/nix/gcroots" "$root/out"
    chmod 1777 "$root/tmp" "$root/out"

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
    install -m 755 ${../tools/in-distro-build.sh} "$root/bootstrap/in-distro-build.sh"
    install -m 644 ${./chroot/README} "$root/bootstrap/README"
    install -m 644 ${osRelease} "$root/etc/os-release"
    echo "freebuff2-bootstrap ${version}" > "$root/etc/freebuff2-bootstrap-version"

    # Deterministic archive, compressed with zstd.
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner \
        -C "$root" -cf - . | zstd -q -T0 -10 -o "$out"
  '';

  # Development tree copied into the live rootfs and visible on the ISO.
  diskReadme = pkgs.writeText "README-DISK.txt" ''
    freebuff2 bootstrap distribution disk ${version}
    =================================================

    Boot: BIOS/El Torito (syslinux isolinux).
    Kernel: /boot/vmlinuz (Nix linuxPackages.kernel)
    Initramfs: /boot/initrd.img (gzip cpio; bootstrap rootfs + /init + /develop)
    Live tools layer: /tools.squashfs (mounted by /init at /run/tools and linked
      into /nix/store and /usr/bin)
    Development tree on the ISO: /develop/

    The live initramfs root already contains everything needed to run and
    develop the bootstrap system:
      /bin/busybox, /bin/bash, /bootstrap/bin/{tcc,make}
      /bootstrap/{bootstrap.sh,verify.sh,in-distro-build.sh,env.sh,README,udhcpc.script}
      /src/*.tar.* + SHA256SUMS (all 19 source packages)
      /develop/ (full repo: flake.nix, flake.lock, all crates, docs, tools, nix, src, assets, manifests)

    Live tools under /usr/bin, mounted from /tools.squashfs (Terraform is
    intentionally not included):
      nix rustc cargo lld cc make pkg-config
      curl jq git python3 age sops wrangler node npm cloudflared tofu
      ssh scp rsync openssl gpg zstd zip unzip file ps ip ss wget modprobe
      postgres psql initdb pg_ctl createdb dropdb createuser dropuser
      PostgreSQL 18 includes the pgvector extension (CREATE EXTENSION vector)
      CA certificates at /etc/ssl/certs/ca-certificates.crt

    ELF and wasm outputs:
      /usr/lib/libzos_*.so, /usr/lib/libipfs_core.so
      /usr/bin/{zos-bootstrap,zos-disk-usage,cf-deploy}
      /usr/share/freebuff2/wasm/*.wasm
      /usr/share/zos/plugins/*.manifest.json

    Rebuild the whole flake inside the distro:
      /bootstrap/in-distro-build.sh /develop /out

    Networking: NIC modules (virtio-net, e1000/e1000e, igb, r8169, etc.) are
    in /lib/modules and /init starts DHCP on the first non-loopback interface.

    Inside the live system:
      /bootstrap/verify.sh
      /bootstrap/bootstrap.sh all
      /bootstrap/bootstrap.sh mes   # extracts GNU Mes source

    Test boot with QEMU (BIOS, serial console, user networking):
      qemu-system-x86_64 -m 2048 -cdrom freebuff2-distribution-${version}.iso \
        -boot d -nographic -netdev user,id=n0 -device virtio-net-pci,netdev=n0

    Host-side extraction of the live rootfs:
      gzip -dc /boot/initrd.img | cpio -idmv
  '';

    copyDevelop = ''
    mkdir -p "$dest/develop"
    cp -a ${repoSource}/share/freebuff2/repo/. "$dest/develop/"
    chmod -R u+w "$dest/develop"
  '';

  kernel = pkgs.linuxPackages.kernel;
  xorriso = pkgs.xorriso;
  syslinux = pkgs.syslinux;

  initrd = pkgs.runCommand "freebuff2-bootstrap-initrd-${version}.cpio.gz" {
    nativeBuildInputs = with pkgs; [ gnutar zstd coreutils findutils gzip cpio python3 ];
  } ''
    set -euo pipefail
    dest="$TMPDIR/ird"
    rm -rf "$dest"
    mkdir -p "$dest"
    zstd -dc ${rootfs} | tar -xf - -C "$dest"
    install -m 755 ${./chroot/boot-init.sh} "$dest/init"
    ${copyDevelop}
    mkdir -p "$dest/dev" "$dest/proc" "$dest/sys" "$dest/tmp" "$dest/run" "$dest/etc" \
             "$dest/out" "$dest/nix/var/nix/db" "$dest/nix/var/nix/profiles" \
             "$dest/nix/var/nix/gcroots"
    chmod 1777 "$dest/tmp" "$dest/out"

    # Minimal boot-time kmod so /init can load NIC/CD/squashfs modules before
    # the live tools layer is mounted.
    while IFS= read -r p; do
      [ -n "$p" ] || continue
      if [ ! -e "$dest$p" ]; then
        mkdir -p "$dest$(dirname "$p")"
        cp -a "$p" "$dest$p"
      fi
    done < "${bootKmodClosure}/store-paths"
    mkdir -p "$dest/usr/bin" "$dest/etc/ssl/certs" "$dest/bootstrap"
    for f in ${bootKmodBins}/*; do
      [ -e "$f" ] || continue
      [ -d "$f" ] && continue
      ln -sf "$f" "$dest/usr/bin/$(basename "$f")"
    done
    install -m 644 ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt \
      "$dest/etc/ssl/certs/ca-certificates.crt"
    install -m 755 ${./chroot/udhcpc.script} "$dest/bootstrap/udhcpc.script"
    printf 'root:x:0:0:root:/root:/bin/sh\n' > "$dest/etc/passwd"
    printf 'root:x:0:\n' > "$dest/etc/group"
    printf '127.0.0.1 localhost\n::1 localhost\n' > "$dest/etc/hosts"
    : > "$dest/etc/resolv.conf"

    # NIC, CD-ROM, loop, and squashfs modules plus dependencies. The module
    # tree is xz-compressed and kmod is in /usr/bin above.
    install -d "$dest/lib/modules"
    MOD_ROOT="${kernel.modules}/lib/modules"
    KVER=$(basename "$(ls -d "$MOD_ROOT"/* | head -1)")
    python3 - "$MOD_ROOT/$KVER" "$dest/lib/modules/$KVER" <<'PY'
import os, shutil, sys
src, dst = sys.argv[1], sys.argv[2]
wanted = ["virtio_pci", "virtio_net", "vmxnet3", "e1000", "e1000e", "igb", "r8169", "tun", "vhost_net", "wireguard", "af_packet", "ata_piix", "ahci", "sr_mod", "isofs", "loop", "squashfs"]
dep, by_name = {}, {}
with open(os.path.join(src, "modules.dep"), encoding="utf-8") as f:
    for line in f:
        line = line.strip()
        if not line or ":" not in line:
            continue
        path, _, deps = line.partition(":")
        path = os.path.normpath(path)
        dep[path] = [os.path.normpath(d) for d in deps.split()]
        base = os.path.basename(path)
        for suffix in (".ko.xz", ".ko.gz", ".ko.zst", ".ko"):
            if base.endswith(suffix):
                by_name[base[:-len(suffix)]] = path
                break
need, stack = set(), [by_name[w] for w in wanted if w in by_name]
while stack:
    p = stack.pop()
    if p in need:
        continue
    need.add(p)
    stack.extend(dep.get(p, []))
os.makedirs(dst, exist_ok=True)
for name in os.listdir(src):
    if name.startswith("modules."):
        sp = os.path.join(src, name)
        if os.path.isfile(sp):
            shutil.copy2(sp, os.path.join(dst, name))
for rel in sorted(need):
    s, d = os.path.join(src, rel), os.path.join(dst, rel)
    os.makedirs(os.path.dirname(d), exist_ok=True)
    shutil.copy2(s, d)
print(f"kernel modules: copied {len(need)} modules and metadata")
PY

    (cd "$dest" && find . -print0 | cpio --null -o --format=newc 2>/dev/null | gzip -n -9 > "$out")
  '';

  liveToolsSquash = pkgs.runCommand "freebuff2-live-tools-${version}.squashfs" {
    nativeBuildInputs = with pkgs; [ squashfsTools coreutils findutils ];
  } ''
    set -euo pipefail
    root="$TMPDIR/tools"
    rm -rf "$root"
    mkdir -p "$root/nix/store" "$root/usr/bin" "$root/etc/ssl/certs"

    while IFS= read -r p; do
      [ -n "$p" ] || continue
      mkdir -p "$root$(dirname "$p")"
      cp -a "$p" "$root$p"
    done < "${liveToolClosure}/store-paths"

    for bindir in ${pkgs.lib.concatStringsSep " " liveToolBinDirs}; do
      [ -d "$bindir" ] || continue
      for f in "$bindir"/*; do
        [ -e "$f" ] || continue
        [ -d "$f" ] && continue
        ln -sf "$f" "$root/usr/bin/$(basename "$f")"
      done
    done

    mkdir -p "$root/usr/lib" "$root/usr/share/zos/plugins" \
             "$root/usr/share/freebuff2/wasm"
    # Native ELF plugins/binaries and wasm plugins from the flake.
    for p in ${lib.concatStringsSep " " (crateTools ++ [ zosPgvector ])}; do
      if [ -d "$p/lib" ]; then
        for f in "$p/lib"/*; do
          [ -e "$f" ] || continue
          ln -sfn "$f" "$root/usr/lib/$(basename "$f")"
        done
      fi
      if [ -d "$p/bin" ]; then
        for f in "$p/bin"/*; do
          [ -e "$f" ] || continue
          ln -sfn "$f" "$root/usr/bin/$(basename "$f")"
        done
      fi
      if [ -d "$p/share/freebuff2/wasm" ]; then
        for f in "$p/share/freebuff2/wasm"/*.wasm; do
          [ -e "$f" ] || continue
          ln -sfn "$f" "$root/usr/share/freebuff2/wasm/$(basename "$f")"
        done
      fi
    done
    install -m 644 ${zosPgvectorManifest} "$root/usr/share/zos/plugins/zos-pgvector.manifest.json"
    if [ -d ${repoSource}/share/freebuff2/repo/deploy ]; then
      for f in ${repoSource}/share/freebuff2/repo/deploy/*.manifest.json; do
        [ -e "$f" ] || continue
        install -m 644 "$f" "$root/usr/share/zos/plugins/$(basename "$f")"
      done
    fi

    install -m 644 ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt \
      "$root/etc/ssl/certs/ca-certificates.crt"
    mksquashfs "$root" "$out" -noappend -comp gzip -all-root -no-xattrs -no-progress
  '';

  iso = pkgs.runCommand "freebuff2-distribution-${version}.iso" {
    nativeBuildInputs = with pkgs; [ xorriso cpio coreutils findutils ];
  } ''
    set -euo pipefail
    isoRoot="$TMPDIR/iso"
    dest="$isoRoot"
    rm -rf "$isoRoot"
    mkdir -p "$isoRoot/boot/isolinux"
    install -m 644 ${kernel}/bzImage "$isoRoot/boot/vmlinuz"
    install -m 644 ${initrd} "$isoRoot/boot/initrd.img"
    install -m 644 ${liveToolsSquash} "$isoRoot/tools.squashfs"
    ${copyDevelop}
    install -m 644 ${syslinux}/share/syslinux/isolinux.bin "$isoRoot/boot/isolinux/isolinux.bin"
    install -m 644 ${syslinux}/share/syslinux/ldlinux.c32 "$isoRoot/boot/isolinux/ldlinux.c32"
    cat > "$isoRoot/boot/isolinux/isolinux.cfg" <<'EOF'
DEFAULT freebuff2
PROMPT 0
TIMEOUT 20
LABEL freebuff2
  KERNEL /boot/vmlinuz
  INITRD /boot/initrd.img
  APPEND console=ttyS0,115200 console=tty0 rdinit=/init
EOF
    install -m 644 ${diskReadme} "$isoRoot/README-DISK.txt"
    xorriso -as mkisofs \
      -o "$out" \
      -V "FREEBUFF2_${version}" \
      -J -R \
      -isohybrid-mbr ${syslinux}/share/syslinux/isohdpfx.bin \
      -c boot/isolinux/boot.cat \
      -b boot/isolinux/isolinux.bin \
      -no-emul-boot -boot-load-size 4 -boot-info-table \
      -isohybrid-gpt-basdat \
      "$isoRoot"
  '';
in
if mode == "packages" then packages
else if mode == "iso" then iso
else rootfs
