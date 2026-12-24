# Build: nix-build zos-nora.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-nora";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/crates/zos-nora/target/release/libzos_nora.so;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "$src" "$out/lib/libzos_nora.so"
    runHook postInstall
  '';
  meta = {
    description = "ZOS Nora plugin compiled as a native library (cdylib).";
  };
}