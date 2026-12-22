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

            # GitHub: /milestone-close waits for CI with `gh run` (tools/ci-wait.sh)
            gh

            # Engine toolchain. Version and components are pinned in rust-toolchain.toml (ADR-0001).
            (rust-bin.fromRustupToolchainFile ./rust-toolchain.toml)
            mold # links in a fraction of GNU ld's time; the shell's RUSTFLAGS variables below use it
            cargo-nextest # test runner; `just test` prints only failures
            cargo-deny # `just licenses`: every dependency's license is on deny.toml's list
            cargo-about # `just notices`: THIRD-PARTY-NOTICES.html, shipped with every build
            gettext # msgfmt, which checks the PO files the export command writes (ENG-LOC-010)

            # Simulated GPU and display for `just test-devices` (tools/devices.sh): Mesa's
            # software Vulkan driver (lavapipe, referenced below), the validation layers,
            # and virtual X11 and Wayland displays.
            vulkan-loader
            vulkan-validation-layers
            vulkan-tools # vulkaninfo, vkcube
            xvfb
            weston
            setxkbmap # switches Xvfb's keyboard layout in layout tests
            xkbcomp
            openbox # a window manager on private X11 displays, for fullscreen tests
            xrdb # sets Xft.dpi on a private X11 display, for scale-factor tests

            # The full profiler's viewer, tracy-capture, and tracy-csvexport (ADR-0033): Tracy
            # 0.13.1, the version of the client the workspace pins (Cargo.toml); a viewer of
            # another version doesn't connect, so check both when nixpkgs is updated.
            tracy

            # Windowing and input (ADR-0005): SDL, pinned with nixpkgs to the version
            # sdl3-sys's `+SDL-` suffix names, found through pkg-config.
            sdl3
            pkg-config

            # Recast and Detour (ADR-0020) build with mkShell's C++ compiler through the `cc`
            # crate, with no CMake. Other native libraries and cargo-xwin are added with the
            # milestone that first needs them (impl/plan.md).
          ];

          # Link with mold. Set here and not in .cargo/config.toml, so a build outside this shell,
          # such as the public-api shell's, still links with its default linker. The Linux
          # targets only: Windows builds natively.
          CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS = "-Clink-arg=-fuse-ld=mold";
          CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS = "-Clink-arg=-fuse-ld=mold";

          # Software Vulkan driver used by tools/devices.sh; the shell doesn't force it, so
          # `DEVICES=host` still reaches a real GPU on a machine that has one.
          MUDWRIGHT_LAVAPIPE_ICD = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.uname.processor}.json";
          VK_LAYER_PATH = "${pkgs.vulkan-validation-layers}/share/vulkan/explicit_layer.d";
          # wgpu loads libvulkan at run time; on NixOS it isn't on the default library path.
          # SDL loads its display-server libraries at run time too; the nixpkgs build finds
          # them itself, and the engine finds SDL through this path when run outside cargo.
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [
            pkgs.vulkan-loader
            pkgs.sdl3
          ];
        };

        # ENG-PHYS-001's check (tools/public-api.sh): `cargo public-api` reads nightly rustdoc
        # JSON, so this shell, and only this one, has a pinned nightly. The engine itself builds
        # on the stable toolchain of rust-toolchain.toml (ADR-0001).
        public-api = pkgs.mkShell {
          packages = [
            pkgs.rust-bin.nightly."2026-11-05".minimal
            pkgs.cargo-public-api
          ];
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
