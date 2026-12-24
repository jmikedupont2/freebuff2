# Build: nix-build zos-bootstrap.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "freebuff2-zos-bootstrap";
  version = "0.1.0";
  src = /home/mdupont/projects/freebuff2/crates/zos-bootstrap/target/release/libzos_bootstrap.so;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "$src" "$out/lib/libzos_bootstrap.so"
    runHook postInstall
  '';
  meta = {
    description = "ZOS bootstrap plugin compiled as a native library (cdylib).";
  };
}