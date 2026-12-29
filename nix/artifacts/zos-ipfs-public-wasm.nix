# Build: nix-build zos-ipfs-public-wasm.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-ipfs-public-wasm";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/assets/zos-ipfs-public.wasm;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm644 "$src" "$out/share/freebuff2/zos-ipfs-public.wasm"
    runHook postInstall
  '';
  meta = {
    description = "ZOS IPFS public plugin compiled to WebAssembly (wasm32-unknown-unknown).";
  };
}