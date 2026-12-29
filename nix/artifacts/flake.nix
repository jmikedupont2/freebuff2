{
  description = "freebuff2 0.1.0 published binaries and development files (2068ad25ca00)";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f system nixpkgs.legacyPackages.${system});
    in {
      packages = forAllSystems (system: pkgs: {
        ipfs-public = import ./ipfs-public.nix { inherit pkgs; };
        ipfs-core-wasm = import ./ipfs-core-wasm.nix { inherit pkgs; };
        zos-bootstrap = import ./zos-bootstrap.nix { inherit pkgs; };
        zos-bootstrap-wasm = import ./zos-bootstrap-wasm.nix { inherit pkgs; };
        zos-diagonalize = import ./zos-diagonalize.nix { inherit pkgs; };
        zos-diagonalize-wasm = import ./zos-diagonalize-wasm.nix { inherit pkgs; };
        zos-ipfs-public = import ./zos-ipfs-public.nix { inherit pkgs; };
        zos-ipfs-public-wasm = import ./zos-ipfs-public-wasm.nix { inherit pkgs; };
        zos-nora = import ./zos-nora.nix { inherit pkgs; };
        zos-nora-wasm = import ./zos-nora-wasm.nix { inherit pkgs; };
        zos-pipelight = import ./zos-pipelight.nix { inherit pkgs; };
        zos-pipelight-wasm = import ./zos-pipelight-wasm.nix { inherit pkgs; };
        zos-plantuml = import ./zos-plantuml.nix { inherit pkgs; };
        zos-plantuml-wasm = import ./zos-plantuml-wasm.nix { inherit pkgs; };
        zos-repo-manager = import ./zos-repo-manager.nix { inherit pkgs; };
        zos-repo-manager-wasm = import ./zos-repo-manager-wasm.nix { inherit pkgs; };
        freebuff2-chat-client = import ./freebuff2-chat-client.nix { inherit pkgs; };
        freebuff2-source = import ./freebuff2-source.nix { inherit pkgs; };
        freebuff2-git-bundle = import ./freebuff2-git-bundle.nix { inherit pkgs; };
        default = import ./ipfs-public.nix { inherit pkgs; };
      });
      apps = forAllSystems (system: pkgs: {
        ipfs-public = { type = "app"; program = "${self.packages.${system}.ipfs-public}/bin/ipfs-public"; };
        default = self.apps.${system}.ipfs-public;
      });
      devShells = forAllSystems (system: pkgs: {
        default = pkgs.mkShell {
          packages = [
            (import ./ipfs-public.nix { inherit pkgs; })
            (import ./freebuff2-source.nix { inherit pkgs; })
          ];
        };
      });
    };
}