# Build: nix-build zos-diagonalize.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-diagonalize";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/crates/zos-diagonalize/target/release/libzos_diagonalize.so;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "$src" "$out/lib/libzos_diagonalize.so"
    runHook postInstall
  '';
  meta = {
    description = "ZOS diagonalize plugin compiled as a native library (cdylib).";
  };
}