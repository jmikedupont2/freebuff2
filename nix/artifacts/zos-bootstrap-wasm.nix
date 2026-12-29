# Build: nix-build zos-bootstrap-wasm.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-bootstrap-wasm";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/assets/zos-bootstrap.wasm;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm644 "$src" "$out/share/freebuff2/zos-bootstrap.wasm"
    runHook postInstall
  '';
  meta = {
    description = "ZOS bootstrap plugin compiled to WebAssembly (wasm32-unknown-unknown).";
  };
}