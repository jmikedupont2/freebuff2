# Build: nix-build zos-repo-manager-wasm.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-repo-manager-wasm";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/assets/zos-repo-manager.wasm;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm644 "$src" "$out/share/freebuff2/zos-repo-manager.wasm"
    runHook postInstall
  '';
  meta = {
    description = "ZOS repo-manager plugin compiled to WebAssembly (wasm32-unknown-unknown).";
  };
}