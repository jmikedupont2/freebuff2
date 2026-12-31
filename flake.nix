{
  description = "freebuff2 0.1.0 — one flake: Rust native + wasm, nix-built site data, and a NixOS chroot closure";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, rust-overlay, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        lib = pkgs.lib;
        stdenv = pkgs.stdenv;
        rustPlatform = (pkgs.extend rust-overlay.overlays.default).rustPlatform;
        writeText = pkgs.writeText;
        fetchurl = pkgs.fetchurl;
        root = self;
        siteArg = { inherit lib stdenv writeText fetchurl; src = root; };
        cratesArg = {
          inherit lib rustPlatform stdenv fetchurl;
          wasmRustPlatform = pkgs.rustPlatform;
          src = root;
          git = pkgs.git;
          expat = pkgs.expat;
          zlib = pkgs.zlib;
          libstdcxx = pkgs.stdenv.cc.cc.lib;
          lld = pkgs.lld;
        };
        site = import ./nix/site.nix siteArg;
        crates = import ./nix/crates.nix cratesArg;
        packages = site.packages // {
          "freebuff2-site-assets" = site.packages."site-assets";
          "freebuff2-zos-plugins" = site.packages."zos-plugins";
          "freebuff2-site-data" = site.packages."site-data";
        } // crates.packages;
        repoSource = import ./nix/repo-source.nix {
          inherit lib pkgs;
          version = "0.1.0";
        };
        rustTools = [ rustPlatform.rust.rustc rustPlatform.rust.cargo ];
        chroot = import ./nix/chroot.nix {
          inherit lib pkgs;
          siteData = packages.freebuff2-site-data;
          plugins = packages.freebuff2-zos-plugins;
          ipfsPublic = packages.zos-ipfs-public;
          crates = crates.packages;
          inherit repoSource;
          extraRuntime = rustTools;
        };
        iso = import ./nix/bootstrap.nix {
          inherit pkgs;
          version = "0.1.0";
          mode = "iso";
          crates = crates.packages;
          extraTools = rustTools;
        };
        wasmPackages = lib.filterAttrs (n: _: lib.hasSuffix "-wasm" n) crates.packages;
        wasmBundle = pkgs.runCommand "freebuff2-wasm" { } ''
          mkdir -p $out/share/freebuff2/wasm
          ${lib.concatMapStringsSep "\n" (p: ''
            cp -a ${p}/share/freebuff2/wasm/*.wasm $out/share/freebuff2/wasm/
          '') (builtins.attrValues wasmPackages)}
          cat > $out/share/freebuff2/wasm/index.html <<'EOF'
          <!doctype html><meta charset="utf-8"><title>freebuff2 wasm</title>
          <h1>freebuff2 wasm plugins</h1><ul>
          <li>zos-nora.wasm</li><li>zos-ipfs-public.wasm</li><li>zos-bootstrap.wasm</li>
          <li>zos-pipelight.wasm</li><li>zos-diagonalize.wasm</li><li>zos-plantuml.wasm</li>
          <li>zos-repo-manager.wasm</li><li>ipfs-core.wasm</li><li>zos-disk-usage.wasm</li></ul>
          EOF
        '';
      in
      {
        packages = packages // {
          "freebuff2-chroot" = chroot;
          "freebuff2-iso" = iso;
          "freebuff2-wasm" = wasmBundle;
        };

        # The same pinned toolchain the packages build with, for the CI jobs
        # that still shell out to cargo (the root `ipfs-public` server, the
        # crates the flake does not package) and for wasm builds on a host
        # without rustup: `nix develop -c cargo build --target wasm32-unknown-unknown`.
        #
        # plantuml-core links -l:libexpat.so.1/-l:libz.so.1/-l:libstdc++.so.6
        # (the same libs crates.nix passes as buildInputs):
        #   buildInputs  -> the nix cc wrapper finds them at link time
        #   RUSTFLAGS    -> rpath, so the binaries and their test harnesses
        #                   start without LD_LIBRARY_PATH
        # No LD_LIBRARY_PATH here on purpose: it would also be inherited by
        # every host tool the scripts call, and python3 would then load a nix
        # glibc-built libexpat and die with "GLIBC_2.36 not found".
        devShells.default = pkgs.mkShell {
          buildInputs = [
            pkgs.expat
            pkgs.zlib
            pkgs.stdenv.cc.cc.lib
          ];
          packages = [
            rustPlatform.rust.rustc
            rustPlatform.rust.cargo
            pkgs.lld
            pkgs.git
          ];
          shellHook = ''
            export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER=${pkgs.lld}/bin/wasm-ld
            # Host target only: the wasm32 target must not get a gnu rpath.
            export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-Wl,-rpath,${lib.makeLibraryPath [ pkgs.expat pkgs.zlib pkgs.stdenv.cc.cc.lib ]}"
          '';
        };
      }
    );
}
