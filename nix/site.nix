# site.nix — deterministic site data package for the static nora site.
{
  lib, stdenv, writeText, fetchurl, src }:

let
  assets = builtins.trace
    "site.nix: using assets dir from src"
    src + "/assets";
  cloudflareAssets = src + "/cloudflare/assets";

  manifest = builtins.toJSON {
    plugins = [
      { name = "zos-nora";                 lib = "libzos_nora.so";                 wasm = "zos-nora.wasm"; }
      { name = "zos-ipfs-public";         lib = "libzos_ipfs_public.so";         wasm = "zos-ipfs-public.wasm"; }
      { name = "zos-bootstrap";           lib = "libzos_bootstrap.so";           wasm = "zos-bootstrap.wasm"; }
      { name = "zos-pipelight";           lib = "libzos_pipelight.so";           wasm = "zos-pipelight.wasm"; }
      { name = "zos-diagonalize";         lib = "libzos_diagonalize.so";         wasm = "zos-diagonalize.wasm"; }
      { name = "zos-plantuml";            lib = "libzos_plantuml.so";            wasm = "zos-plantuml.wasm"; }
      { name = "zos-repo-manager";        lib = "libzos_repo_manager.so";        wasm = "zos-repo-manager.wasm"; }
      { name = "ipfs-core";               lib = "libipfs_core.so";               wasm = "ipfs-core.wasm"; }
      { name = "zos-pgvector";            lib = "libzos_pgvector.so";            wasm = null; }
      { name = "zos-disk-usage";          lib = "libzos_disk_usage.so";          wasm = "zos-disk-usage.wasm"; }
    ];
  };

  siteAssets = stdenv.mkDerivation {
    pname = "freebuff2-site-assets";
    version = "0.1.0";
    src = assets;
    dontUnpack = true;
    installPhase = ''
      mkdir -p $out/share/freebuff2/site
      cp -a $src/. $out/share/freebuff2/site/
    '';
    meta = { description = "Static site assets: html/js/wasm + chat."; };
  };

  zosPlugins = stdenv.mkDerivation {
    pname = "freebuff2-zos-plugins";
    version = "0.1.0";
    src = assets;
    dontUnpack = true;
    installPhase = ''
      mkdir -p $out/lib $out/share/freebuff2/plugins
      cp $src/zos-nora.wasm $out/share/freebuff2/plugins/
      cp $src/zos-ipfs-public.wasm $out/share/freebuff2/plugins/
      cp $src/zos-bootstrap.wasm $out/share/freebuff2/plugins/
      cp $src/zos-pipelight.wasm $out/share/freebuff2/plugins/
      cp $src/zos-diagonalize.wasm $out/share/freebuff2/plugins/
      cp $src/zos-plantuml.wasm $out/share/freebuff2/plugins/
      cp $src/zos-repo-manager.wasm $out/share/freebuff2/plugins/
      cp $src/ipfs-core.wasm $out/share/freebuff2/plugins/
      cp $src/disk-usage.wasm $out/share/freebuff2/plugins/zos-disk-usage.wasm
      cat ${writeText "manifest.json" manifest} > $out/share/freebuff2/plugins/manifest.json
    '';
    meta = { description = "Nix-built wasm ZOS plugins + manifest."; };
  };

  siteData = stdenv.mkDerivation {
    pname = "freebuff2-site-data";
    version = "0.1.0";
    src = src;
    buildInputs = [ siteAssets zosPlugins ];
    installPhase = ''
      mkdir -p $out/share/freebuff2/data
      cp -a $src/assets $out/share/freebuff2/data/assets
      cp -a $src/cloudflare/assets $out/share/freebuff2/data/cloudflare-assets
    '';
    meta = { description = "Deterministic site data package for static nora site."; };
  };

in
{
  packages = {
    "site-assets" = siteAssets;
    "zos-plugins" = zosPlugins;
    "site-data" = siteData;
  };
}
