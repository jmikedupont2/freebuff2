# chroot.nix — a self-contained root closure that holds the binaries and wasm files.
# Use it as the base for a NixOS chroot: unpack $out into a rootfs and chroot in.
{
  lib, pkgs, crates, siteData, plugins, ipfsPublic
}:

let
  runtime = [
    pkgs.busybox
    pkgs.bash
    pkgs.coreutils
    pkgs.curl
    pkgs.jq
    pkgs.git
    pkgs.cacert
    ipfsPublic
    siteData
    plugins
  ];
in
pkgs.buildEnv {
  pname = "freebuff2-chroot";
  version = "0.1.0";
  paths = runtime ++ builtins.attrValues crates;
  pathsToLink = [ "/bin" "/lib" "/share" "/etc" ];
  postBuild = ''
    mkdir -p $out/root $out/tmp $out/proc $out/sys $out/dev
    cat > $out/README-CHROOT.txt <<'EOF'
freebuff2 chroot closure
Contains: native ZOS plugin libraries, zos-ipfs-public, site data, wasm plugins, busybox.
Use: mkdir -p rootfs && cp -a $out/. rootfs/ && mount --bind /proc rootfs/proc && chroot rootfs /bin/bash
EOF
  '';
  meta = {
    description = "NixOS chroot root closure with freebuff2 binaries, libs, and wasm data.";
  };
}
