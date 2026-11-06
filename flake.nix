{
  description = "Mudwright, a reusable RPG engine, and Mudgrave, the first game built on it";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { nixpkgs, rust-overlay, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (
            import nixpkgs {
              inherit system;
              overlays = [ rust-overlay.overlays.default ];
            }
          )
        );
    in
    {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            # Docs tooling
            just
            rumdl # Markdown linter
            typos # spellchecker
            lychee # external link checker
            python3 # tools/*.py (stdlib only)

            # Nix
            nixfmt

            # Engine toolchain. Version and components are pinned in rust-toolchain.toml (ADR-0001).
            (rust-bin.fromRustupToolchainFile ./rust-toolchain.toml)
            cargo-nextest # test runner; `just test` prints only failures

            # Native libraries (SDL3, Vulkan, cmake for Recast) and cargo-xwin are added
            # with the milestone that first needs them (impl/plan.md).
          ];
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
