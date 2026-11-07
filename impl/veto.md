# Veto list

Choices Claude made during implementation that Nico may want to undo. One line per choice, newest last, added in the commit that made the choice. Milestone summaries go here too.

Nico: delete a line once you accept it. To veto one, find its commit with `git blame impl/veto.md` and revert it, or say what to change.

Kinds: `spec` (a spec edit that fills a gap or fixes a requirement), `adr` (an ADR Claude accepted), `dep` (a new third-party dependency), `defer` (a MUST requirement deferred for a reason other than `later:`), `plan` (a change to impl/plan.md), `milestone` (a milestone summary).

## Entries

<!-- Format: - `kind` <ID or file>: <what was chosen, and why, in one sentence> -->
- `spec` ENG-ARCH-001: workspace tools declare `kind = "tool"` and no engine or game crate may depend on one, so the checker crate `tools/archcheck` can live in the workspace and run with `just test`.
- `dep` serde_json: reads `cargo metadata` output in `tools/archcheck`.
- `dep` toml: reads the root manifest's profiles in `tools/archcheck` (`cargo metadata` doesn't report them).
- `spec` ENG-ARCH Crate layering: names the native-code allowlist file (`tools/archcheck/native-allowlist.toml`) and makes a workspace crate that builds native code itself its own wrapper, since the spec named no path and a wrapper such as navigation may compile its C++ itself.
- `spec` ENG-ARCH Crate layering: a `kind = "tool"` crate must live in `tools/`, so no engine crate can declare itself a tool to skip the checks (conformance review of M0).
- `milestone` M0: 2 reqs covered (ENG-ARCH-001, ENG-ARCH-011); 6 partial, moved by `later:` to M2, M13, M17, M19, M22; CI passed on x86-64 Linux and Windows (run 42354391420); overruled: a workspace crate that builds native code may be used by several crates, since it is the wrapper (ENG-ARCH-012), and the plan.md edits in c70aff0 came with the harness setup, not from implementation, so they get no `plan` line; no questions parked.
- `dep` glam: the engine's math types, re-exported by the core crate at the version ADR-0034 pins (0.34.1).
- `dep` trybuild: runs the compile-fail tests that ENG-CORE-020 and ENG-CORE-064 accept with, as a dev-dependency of the core crate.
- `dep` log: the logging facade ENG-CORE-011 names; the ECS crate logs skipped structural changes on stale entity IDs at debug level through it (0.4.35).
- `spec` ENG-CORE Per-phase timers: a system registered with a budget row its phase doesn't allow panics at startup, naming the system and the row, since the spec said only which rows each phase allows.
- `defer` ENG-CORE-017: the 100,000-entity chain runs in a test, but its 10 s bound waits for the reference machine (`ref-machine`).
- `dep` jiff: local time for timing-capture file names (`timing-YYYYMMDD-HHMMSS.csv`), which std can't give; pure Rust, MIT or Unlicense (0.2.39).
- `milestone` M1: 59 reqs covered, 2 partial on `ref-machine` (ENG-CORE-013, ENG-CORE-017); 12 moved by `later:` to M3, M5, M7, M17, M19, M22 (ENG-CORE-002, 005, 012, 032, 041, 046, 049, 051, 053, 054, 055, 056); CI passed on x86-64 Linux and Windows (run 42369493986) after one fix (the ref-machine benchmark had been `#[ignore]`d, which `test-devices` runs); overruled: an explicit-stamp hook for ENG-CORE-049 (epochs never decrease, so contents added after a replacement always count as changed; the test checks the reset last-run epoch instead), and testing ENG-CORE-002/005 now with a placeholder format (it would be replaced by ENG-SAVE's generic records in M7); no questions parked.
- `spec` ENG-PLAT Analog tuning: an analog binding without tuning fields gets a dead zone of 0.15 and a linear curve, since ENG-DATA sends missing fields to ENG-PLAT's defaults and ENG-PLAT named only the thresholds.
- `dep` sdl3-sys: the generated SDL bindings ADR-0005 names, wrapped by the platform crate alone; Zlib (0.7.2+SDL-3.4.18, matching nixpkgs' SDL 3.4.18).
- `dep` SDL 3.4.18 binaries (tools/sdl.toml): the Windows CI fetches SDL's official prebuilt VC package and checks its recorded SHA-256, chosen over a source build because the cross toolchain waits on Q-025; the dev shell and Linux CI use nixpkgs' SDL, with pkg-config, setxkbmap, and xkbcomp added to the flake.
- `dep` openbox in the dev shell: a window manager on private Xvfb displays, since X11 borderless fullscreen needs one; focus-dependent device tests run as child processes on their own Xvfb, because windows of parallel tests on the shared display move focus.
- `defer` ENG-PLAT-012 (MAY): gyroscope readings left out for now (`optional`); SDL offers them, so adding them later changes no API.
- `defer` ENG-PLAT-003: blocked on Q-025 (cargo-xwin accepts Microsoft licenses); Windows builds come from the CI runner until it is answered.
- `milestone` M2: 19 reqs left in M2: 8 covered, 9 partial on `hardware` (ENG-PLAT-010, 011, 013, 035, 042, 048, 052, 058, 064), 2 deferred (ENG-PLAT-003 on `blocked:Q-025`, ENG-PLAT-012 `optional`); 43 moved by `later:` to M3, M5, M11, M12, M17, M18, M22 (most need the test game running: main loop M3, screens M17, release build M22); CI passed on x86-64 Linux and Windows (run 42375383214) on the first push; overruled: a drag test for the 640x360 minimum (the engine sets the minimum; dragging needs a real desktop), XTest injection for raw capture motion (XTest motion goes through the server's acceleration path, so it proves nothing about the raw path), and SDL-side rumble durations (the virtual-joystick callback gets none); note: the Windows CI runner runs no device tests, so Windows window and gamepad code is checked there only by compiling and by the dummy-driver test; no questions parked.
