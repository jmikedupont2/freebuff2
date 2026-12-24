# Build: nix-build zos-plantuml.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-plantuml";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/crates/zos-plantuml/target/release/libzos_plantuml.so;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "$src" "$out/lib/libzos_plantuml.so"
    runHook postInstall
  '';
  meta = {
    description = "ZOS plantuml plugin compiled as a native library (cdylib).";
  };
}