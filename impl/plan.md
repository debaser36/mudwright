# Implementation plan

The order in which the engine gets built. `tools/trace.py` reads this file: every engine requirement belongs to exactly one milestone, through its spec on a `Specs:` line or by ID on a `Requirements:` line, which wins over the spec. A `later:M<n>` entry in `deferred.toml` moves a requirement to a later milestone.

Milestones follow ENG-ARCH's subsystem spec order, since each spec depends only on the specs before it. ENG-ARCH and ENG-GOAL requirements sit with the subsystem that first makes them testable, and the rest are in the final milestone. `/implement` may pull a requirement into an earlier milestone, by adding it to that milestone's `Requirements:` line, when a unit makes it testable sooner.

**Exit criterion, every milestone**: no open requirement (partial and deferred ones may remain), `just gate` passes, `/milestone-close` has run the conformance review and fixed its findings, CI passes on x86-64 Linux and Windows once the repository has a GitHub remote, and the commit is tagged `m<n>`.

**Test environment**: the dev shell simulates a GPU and displays for device tests (`tools/devices.sh`: Mesa's lavapipe, the Vulkan validation layers, Xvfb, a headless Weston). Development runs on aarch64, so x86-64 code paths are checked only by CI (`.github/workflows/ci.yml`): the gate and the device tests on x86-64 Linux, and a native build with the tests on Windows, run once per milestone by `/milestone-close`. A real GPU and its driver, gamepads, audio devices, and monitors wait for Nico's laptop sessions (`hardware` deferrals, listed by `just trace deferred hardware`); budget measurements wait for the reference machine (`ref-machine`).

**Dev-shell additions** come with the milestone that first needs them, as `flake.nix` packages: SDL3 in M2 (ADR-0005), the C++ toolchain and cmake for Recast and Detour in M12 (ADR-0020); a software Vulkan driver on the Windows runner comes in M11. The Windows cross-build from the dev shell (ENG-PLAT-003) needs cargo-xwin, which accepts Microsoft's SDK license; that waits for Q-025. Until then, Windows builds come from the CI runner.

## M0: Workspace and build checks

The CI checks ENG-ARCH and ENG-GOAL define over the workspace, run by `just gate`. Checks about crates that don't exist yet are tested against fixture workspaces and stay partial until those crates arrive.

Requirements: ENG-ARCH-001, ENG-ARCH-011, ENG-ARCH-012, ENG-ARCH-037, ENG-ARCH-043, ENG-ARCH-046, ENG-GOAL-001, ENG-GOAL-017

## M1: Core and ECS

Specs: ENG-CORE
Requirements: ENG-ARCH-005, ENG-ARCH-010, ENG-ARCH-042

## M2: Platform

Specs: ENG-PLAT

## M3: Main loop and application states

Specs: ENG-LOOP
Requirements: ENG-ARCH-003, ENG-ARCH-018, ENG-ARCH-022, ENG-ARCH-026, ENG-ARCH-028, ENG-ARCH-029, ENG-ARCH-030, ENG-ARCH-040, ENG-ARCH-044

## M4: Assets and streaming

Specs: ENG-ASSET

## M5: Data content

Specs: ENG-DATA
Requirements: ENG-ARCH-009, ENG-ARCH-015

## M6: World and areas

Specs: ENG-WORLD
Requirements: ENG-ARCH-017, ENG-ARCH-020, ENG-ARCH-024, ENG-ARCH-025, ENG-ARCH-031, ENG-ARCH-032, ENG-ARCH-035, ENG-ARCH-038, ENG-ARCH-039

## M7: World state and saves

Specs: ENG-SAVE
Requirements: ENG-ARCH-006, ENG-ARCH-016

## M8: Entities and inventories

Specs: ENG-ENT

## M9: Time and simulation

Specs: ENG-SIM

## M10: Dialogue and quests

Specs: ENG-DLG

## M11: Rendering

Specs: ENG-REN
Requirements: ENG-ARCH-021, ENG-ARCH-027

## M12: Physics and movement

Specs: ENG-PHYS

## M13: Terrain

Specs: ENG-TER

## M14: Animation and effects

Specs: ENG-ANIM

## M15: Combat

Specs: ENG-CMB

## M16: Audio

Specs: ENG-AUD

## M17: UI

Specs: ENG-UI

## M18: Localization

Specs: ENG-LOC

## M19: Editor

Specs: ENG-EDIT
Requirements: ENG-ARCH-007, ENG-ARCH-019

## M20: Mods

Specs: ENG-MOD

## M21: Diagnostics

Specs: ENG-DIAG
Requirements: ENG-ARCH-004

## M22: Test game, benchmark scene, and budgets

The test game's scenes and coverage table (ENG-GOAL-039), the benchmark scene, and the end-to-end goals. Measurements that need the reference machine are deferred as `ref-machine`, with the test that measures them in place.

Specs: ENG-GOAL, ENG-ARCH
