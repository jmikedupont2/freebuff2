# Build: nix-build zos-pipelight.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-pipelight";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/crates/zos-pipelight/target/release/libzos_pipelight.so;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "$src" "$out/lib/libzos_pipelight.so"
    runHook postInstall
  '';
  meta = {
    description = "ZOS pipelight plugin compiled as a native library (cdylib).";
  };
}