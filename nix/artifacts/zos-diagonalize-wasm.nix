# Build: nix-build zos-diagonalize-wasm.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-diagonalize-wasm";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/assets/zos-diagonalize.wasm;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm644 "$src" "$out/share/freebuff2/zos-diagonalize.wasm"
    runHook postInstall
  '';
  meta = {
    description = "ZOS diagonalize plugin compiled to WebAssembly (wasm32-unknown-unknown).";
  };
}