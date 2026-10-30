{
  description = "Mudwright, a reusable RPG engine, and Mudcrown, the first game built on it";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { nixpkgs, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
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
            python3 # tools/check_docs.py (stdlib only)

            # Nix
            nixfmt

            # Engine toolchain: added once the implementation-language ADR is accepted.
          ];
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
