# chroot.nix — a self-contained root closure that holds the binaries, wasm
# files, toolchain, and full repo source for rebuilding on top of the ISO.
# Use it as the base for a NixOS chroot: unpack $out into a rootfs and chroot in.
{
  lib, pkgs, crates, siteData, plugins, ipfsPublic,
  repoSource ? null,
  extraRuntime ? []
}:

let
  runtime = [
    pkgs.busybox
    pkgs.bash
    pkgs.coreutils
    pkgs.curl
    pkgs.jq
    pkgs.git
    pkgs.python3
    pkgs.cacert
    pkgs.nix
    pkgs.rustc
    pkgs.cargo
    pkgs.lld
    pkgs.stdenv.cc
    pkgs.binutils
    pkgs.gnumake
    pkgs.pkg-config
    ipfsPublic
    siteData
    plugins
  ] ++ extraRuntime ++ lib.optional (repoSource != null) repoSource;
in
pkgs.buildEnv {
  pname = "freebuff2-chroot";
  version = "0.1.0";
  paths = runtime ++ builtins.attrValues crates;
  pathsToLink = [ "/bin" "/lib" "/share" "/etc" ];
  postBuild = ''
    mkdir -p $out/root $out/tmp $out/proc $out/sys $out/dev $out/out \
             $out/nix/store $out/nix/var/nix/db $out/nix/var/nix/profiles \
             $out/nix/var/nix/gcroots
    if [ -d ${if repoSource == null then "/nonexistent" else "${repoSource}/share/freebuff2/repo"} ]; then
      mkdir -p $out/develop
      cp -a ${if repoSource == null then "/nonexistent" else "${repoSource}/share/freebuff2/repo"}/. $out/develop/
      chmod -R u+w $out/develop
    fi
    cat > $out/README-CHROOT.txt <<'EOF'
freebuff2 chroot closure
Contains: native ELF ZOS plugin libraries, wasm plugins, site data,
Nix + Rust/Cargo + wasm-ld + C toolchain, and the /develop repo source.
Use: mkdir -p rootfs && cp -a $out/. rootfs/ && mount --bind /proc rootfs/proc && chroot rootfs /bin/bash
Then rebuild inside: /develop/tools/in-distro-build.sh /develop /out
EOF
  '';
  meta = {
    description = "NixOS chroot root closure with freebuff2 binaries, libs, wasm data, toolchain, and source.";
  };
}
