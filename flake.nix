{
  description = "Linak desk controller";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "aarch64-darwin" ];
      forAllSystems = f:
        nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (pkgs: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "linakctl";
          version = "0.1.0";
          src = ./.;
          cargoLock.lockFile = ./Cargo.lock;
        };
      });

      # `nix flake check` builds the app, runs `cargo test`, then lints.
      checks = forAllSystems (pkgs: {
        build = self.packages.${pkgs.system}.default;

        lint = self.packages.${pkgs.system}.default.overrideAttrs (old: {
          pname = "linakctl-lint";
          nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.clippy pkgs.rustfmt ];
          buildPhase = ''
            cargo clippy --all-targets -- -D warnings
            cargo fmt --check
          '';
          doCheck = false;
          installPhase = "touch $out";
        });
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            rust-analyzer
            # Run the working tree by name: `linakctl up` instead of
            # `cargo run -- up`. Rebuilds first if the sources changed.
            (writeShellScriptBin "linakctl" ''exec cargo run --quiet -- "$@"'')
          ];
        };
      });
    };
}
