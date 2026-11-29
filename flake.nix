{
  description = "ferris, a modular Discord bot";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, rust-overlay, flake-utils }:
    (flake-utils.lib.eachDefaultSystem (system:
      let
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs {
          inherit system overlays;
        };

        # Shared with CI via rust-toolchain.toml
        rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

      in
      {
        devShells.default = pkgs.mkShell {
          buildInputs = with pkgs; [
            rustToolchain
            cargo-watch
            cargo-edit
            cargo-lambda
            zig
            awscli2
            aws-sam-cli
          ];

          env = {
            RUST_BACKTRACE = "1";
          };

          shellHook = ''
            # AWS profiles for this project live in ./.aws/config (gitignored), not ~/.aws,
            # and commands default to the ferris account
            export AWS_CONFIG_FILE="$PWD/.aws/config"
            export AWS_PROFILE="''${AWS_PROFILE:-ferris-admin}"
            export AWS_REGION=us-east-2

            echo "ferris development environment"
            echo "Rust version: $(rustc --version)"
            echo "Cargo version: $(cargo --version)"
            echo ""
            echo "Available commands:"
            echo "  cargo test                             - Run tests"
            echo "  sam build && sam deploy                - Build and deploy to AWS"
            echo "  cargo run --bin register-commands      - Register slash commands (requires .env)"
            echo "  cargo run --bin register-commands -- --guild <id> - Register to one test server"
          '';
        };
      }
    ));
}
