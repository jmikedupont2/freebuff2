# Build: nix-build kant-pastebin.nix
{ pkgs ? import <nixpkgs> {} }:
pkgs.stdenv.mkDerivation {
  pname = "kant-pastebin";
  version = "0.2.0";
  src = /home/mdupont/projects/pastebin-microsite-wt/;  # Source directory containing Cargo.toml and src/
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "$src/target/release/kant-pastebin" "$out/bin/kant-pastebin"
    runHook postInstall
  '';
  meta = {
    description = "Kant pastebin server - Rust binary crate";
    homepage = "https://github.com/mdupont/kant-pastebin";
    license = "MIT";
  };
}