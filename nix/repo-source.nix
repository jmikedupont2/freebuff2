# repo-source.nix — the tracked repo tree, filtered for the distribution disk.
{ lib, pkgs, version ? "0.1.0" }:

let
  root = ../.;
  tree = lib.cleanSourceWith {
    src = root;
    filter = path: type:
      let
        rel = lib.removePrefix (toString root) (toString path);
      in
      !(rel == "/.git" || lib.hasPrefix "/.git/" rel)
      && !(rel == "/target" || lib.hasInfix "/target/" rel || lib.hasInfix "/target" rel)
      && !(rel == "/.freebuff" || lib.hasPrefix "/.freebuff/" rel)
      && !(rel == "/result" || lib.hasPrefix "/result-" rel)
      && !(lib.hasPrefix "/freebuff-chat" rel)
      && !(rel == "/cloudflare/.wrangler" || lib.hasPrefix "/cloudflare/.wrangler/" rel)
      && !(rel == "/publish/work" || lib.hasPrefix "/publish/work/" rel)
      && !(rel == "/publish/bootstrap" || lib.hasPrefix "/publish/bootstrap/" rel)
      && !(rel == "/publish/bootstrap-packages" || lib.hasPrefix "/publish/bootstrap-packages/" rel)
      && !(rel == "/publish/iso" || lib.hasPrefix "/publish/iso/" rel)
      && !(rel == "/publish/three-phase" || lib.hasPrefix "/publish/three-phase/" rel)
      && !(lib.hasSuffix ".iso" rel || lib.hasSuffix ".iso.age" rel)
      && !(rel == "/publish/paste-tiles" || lib.hasPrefix "/publish/paste-tiles/" rel)
      && !(lib.hasSuffix "/oci" rel || lib.hasInfix "/oci/" rel);
  };
in
pkgs.runCommand "freebuff2-repo-${version}" { } ''
  mkdir -p $out/share/freebuff2/repo
  cp -a ${tree}/. $out/share/freebuff2/repo/
  chmod -R u+w $out/share/freebuff2/repo
''
