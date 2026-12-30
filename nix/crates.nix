# crates.nix — native Rust crate outputs only.
{
  lib, rustPlatform, wasmRustPlatform, src, git, stdenv, fetchurl, expat, zlib, libstdcxx, lld }:

let
  nativeCrates = [
    { dir = "crates/zos-nora";              lib = "libzos_nora.so"; }
    { dir = "crates/zos-ipfs-public";      lib = "libzos_ipfs_public.so"; }
    { dir = "crates/zos-bootstrap";        lib = "libzos_bootstrap.so"; }
    { dir = "crates/zos-pipelight";        lib = "libzos_pipelight.so"; }
    { dir = "crates/zos-diagonalize";      lib = "libzos_diagonalize.so"; }
    { dir = "crates/zos-plantuml";         lib = "libzos_plantuml.so"; }
    { dir = "crates/zos-repo-manager";     lib = "libzos_repo_manager.so"; }
    { dir = "crates/ipfs-core";            lib = "libipfs_core.so"; }
    { dir = "crates/zos-pgvector";         lib = "libzos_pgvector.so"; }
    { dir = "crates/zos-disk-usage";       lib = "libzos_disk_usage.so"; features = "--features cli"; }
    { dir = "crates/cf-deploy";            lib = "libcf_deploy.so"; features = "--features cli"; }
  ];

  crateName = c: (builtins.elemAt (builtins.split "/" c.dir) (builtins.length (builtins.split "/" c.dir) - 1));
  runtimeLibs = lib.makeLibraryPath [ expat zlib libstdcxx ];

  # zos-plantuml links a prebuilt graphviz_api static library. Its build.rs
  # downloads this tarball when not given a path; fetch it deterministically.
  graphvizNative = stdenv.mkDerivation {
    pname = "graphviz-anywhere-native";
    version = "0.2.6";
    src = fetchurl {
      url = "https://github.com/Actrium/supramark/releases/download/v0.2.6/graphviz-native-linux-x86_64.tar.gz";
      sha256 = "d11a8103d8b9dd18cd68f258e1333acc06845539291599db22e6ef78f9e1d5d7";
    };
    unpackPhase = ''
      tar xzf $src
    '';
    sourceRoot = ".";
    dontBuild = true;
    installPhase = ''
      mkdir -p $out
      cp -a lib include $out/
    '';
  };

  mkNative = c:
    let
      pname = crateName c;
      needsGraphviz = pname == "zos-plantuml";
    in
    rustPlatform.buildRustPackage ({
      inherit pname;
      version = "0.1.0";
      src = src;
      cargoRoot = c.dir;
      cargoLock = { lockFile = "${src}/${c.dir}/Cargo.lock"; };
      nativeBuildInputs = [ git ];
      buildPhase = ''
        cargo build --release --locked ${c.features or ""} --manifest-path ${c.dir}/Cargo.toml
      '';
      checkPhase = ''
        cd ${c.dir}
        export LD_LIBRARY_PATH="${runtimeLibs}:''${LD_LIBRARY_PATH:-}"
        cargo test --offline --release ${c.features or ""}
      '';
      installPhase = ''
        mkdir -p $out/lib $out/bin
        if [ -f target/release/${c.lib} ]; then
          cp target/release/${c.lib} $out/lib/
        else
          echo "crate ${pname}: expected ${c.lib} not found in target/release" >&2
          exit 1
        fi
        if [ -x target/release/${pname} ]; then
          cp target/release/${pname} $out/bin/
        fi
      '';
    } // lib.optionalAttrs needsGraphviz {
      buildInputs = [ expat zlib libstdcxx ];
      env = { GRAPHVIZ_ANYWHERE_DIR = "${graphvizNative}"; };
    });

  # wasm32-unknown-unknown outputs. zos-pgvector needs a host Postgres FFI and is native-only.
  wasmCrates = [
    { dir = "crates/zos-nora";          wasm = "zos_nora.wasm"; }
    { dir = "crates/zos-ipfs-public";   wasm = "zos_ipfs_public.wasm"; }
    { dir = "crates/zos-bootstrap";     wasm = "zos_bootstrap.wasm"; }
    { dir = "crates/zos-pipelight";     wasm = "zos_pipelight.wasm"; }
    { dir = "crates/zos-diagonalize";   wasm = "zos_diagonalize.wasm"; }
    { dir = "crates/zos-plantuml";      wasm = "zos_plantuml.wasm"; }
    { dir = "crates/zos-repo-manager";  wasm = "zos_repo_manager.wasm"; }
    { dir = "crates/ipfs-core";         wasm = "ipfs_core.wasm"; }
    { dir = "crates/zos-disk-usage";    wasm = "zos_disk_usage.wasm"; }
    { dir = "crates/cf-deploy";         wasm = "cf_deploy.wasm"; }
  ];

  mkWasm = c:
    let
      pname = "${crateName c}-wasm";
      needsGraphviz = crateName c == "zos-plantuml";
    in
    wasmRustPlatform.buildRustPackage ({
      inherit pname;
      version = "0.1.0";
      src = src;
      cargoRoot = c.dir;
      cargoLock = { lockFile = "${src}/${c.dir}/Cargo.lock"; };
      nativeBuildInputs = [ lld ];
      buildPhase = ''
        export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER="${lld}/bin/wasm-ld"
        cargo build --release --locked --target wasm32-unknown-unknown \
          --manifest-path ${c.dir}/Cargo.toml
      '';
      doCheck = false;
      installPhase = ''
        mkdir -p $out/share/freebuff2/wasm
        wasm=$(find . -path '*/target/wasm32-unknown-unknown/release/*.wasm' -name '${c.wasm}' | head -n 1)
        if [ -z "$wasm" ] || [ ! -f "$wasm" ]; then
          echo "crate ${pname}: expected ${c.wasm} under */target/wasm32-unknown-unknown/release/" >&2
          find . -name '*.wasm' >&2 || true
          exit 1
        fi
        cp "$wasm" "$out/share/freebuff2/wasm/$(basename "$wasm" | sed 's/_/-/g')"
      '';
    } // lib.optionalAttrs needsGraphviz {
      env = { GRAPHVIZ_ANYWHERE_DIR = "${graphvizNative}"; };
    });

in
{
  packages = lib.listToAttrs (map (c: { name = crateName c; value = mkNative c; }) nativeCrates)
    // lib.listToAttrs (map (c: { name = "${crateName c}-wasm"; value = mkWasm c; }) wasmCrates);
}
