{
  description = "Linak desk controller";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  # The development VM only. It pins GNOME 49, because the extension
  # metadata names one shell version. See devvm.nix.
  inputs.nixpkgs-gnome.url = "github:NixOS/nixpkgs/nixos-25.11";

  outputs = { self, nixpkgs, nixpkgs-gnome }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "aarch64-darwin" ];
      forAllSystems = f:
        nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = nixpkgs.lib.recursiveUpdate
        (forAllSystems (pkgs: {
          default = pkgs.rustPlatform.buildRustPackage {
            pname = "linakctl";
            version = "0.1.0";
            src = ./.;
            cargoLock.lockFile = ./Cargo.lock;
          };

          # The extension where the shell looks for it in a profile, which is
          # `share/gnome-shell/extensions/<uuid>`. Read 2026-09-17 from the store path of
          # `gnomeExtensions.bluetooth-battery-meter`.
          gnome-extension = pkgs.runCommand "linakctl-gnome-extension" { } ''
            install -Dm444 -t $out/share/gnome-shell/extensions/linakctl@dnadales \
              ${./gnome-extension}/*
          '';
        }))
        {
          x86_64-linux.devvm = self.nixosConfigurations.devvm.config.system.build.vm;
        };

      # `nix run .#devvm` opens a GNOME session with the extension installed. QEMU
      # answers an unset $LINAKCTL_EXTENSION with "failed to open ''", which names no
      # next action, so the run stops before QEMU starts.
      apps.x86_64-linux.devvm = {
        type = "app";
        program = toString (nixpkgs.legacyPackages.x86_64-linux.writeShellScript "devvm" ''
          if [ ! -f "$LINAKCTL_EXTENSION/metadata.json" ]; then
            echo "error: LINAKCTL_EXTENSION names no extension directory, run" \
                 "'export LINAKCTL_EXTENSION=\$PWD/gnome-extension' in the linakctl checkout" >&2
            exit 2
          fi
          exec ${self.packages.x86_64-linux.devvm}/bin/run-deskvm-vm "$@"
        '');
      };

      nixosConfigurations.devvm = nixpkgs-gnome.lib.nixosSystem {
        system = "x86_64-linux";
        modules = [
          ./devvm.nix
          # `nixosSystem` does not carry the VM builder, which `nixos-rebuild build-vm`
          # adds itself. Without it `virtualisation.forwardPorts` does not exist.
          "${nixpkgs-gnome}/nixos/modules/virtualisation/qemu-vm.nix"
        ];
      };

      # `nix flake check` builds the app, runs `cargo test`, then lints.
      checks = forAllSystems (pkgs: {
        build = self.packages.${pkgs.system}.default;

        # The extension has no test suite, because the shell is the only judge of a
        # panel button. This catches the two failures that cost a login to find: a
        # syntax error, and metadata the shell rejects without a message.
        extension = pkgs.runCommand "linakctl-extension-check"
          { nativeBuildInputs = [ pkgs.esbuild pkgs.jq ]; } ''
            esbuild ${./gnome-extension/extension.js} --format=esm > /dev/null
            jq -e 'has("uuid") and has("name") and has("description")
                   and has("shell-version")' ${./gnome-extension/metadata.json} > /dev/null
            touch $out
          '';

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
