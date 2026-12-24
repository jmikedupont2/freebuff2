# Build: nix-build zos-repo-manager.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-repo-manager";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/crates/zos-repo-manager/target/release/libzos_repo_manager.so;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "$src" "$out/lib/libzos_repo_manager.so"
    runHook postInstall
  '';
  meta = {
    description = "ZOS repo-manager plugin compiled as a native library (cdylib).";
  };
}