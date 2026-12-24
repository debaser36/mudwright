//! Checks of the CI configuration that ENG-PLAT and ENG-PHYS name.

use std::path::Path;

fn ci() -> String {
    read(".github/workflows/ci.yml")
}

/// A file of the workspace, by its path from the root.
fn read(path: &str) -> String {
    let full = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{path}: {e}"))
}

// req: ENG-DATA-021, ENG-MOD-024
#[test]
fn ci_fuzzes_the_parsers_every_night_and_the_mod_targets_per_milestone() {
    let fuzz = read(".github/workflows/fuzz.yml");
    assert!(fuzz.contains("- cron: "));
    assert!(fuzz.contains("tags: ['m*']"));
    let parsers = job(&fuzz, "parsers").join("\n");
    assert!(parsers.contains("github.event_name != 'push'"));
    assert!(parsers.contains("just fuzz 3600 ${{ github.run_id }} parsers"));
    let mods = job(&fuzz, "mods").join("\n");
    assert!(mods.contains("github.event_name != 'schedule'"));
    assert!(mods.contains("just fuzz 600 ${{ github.run_id }} mods"));
    for job in [parsers, mods] {
        assert!(job.contains("if: failure()") && job.contains("actions/upload-artifact@"));
    }
}

/// The lines of one job of the workflow, from its key to the next job.
fn job<'a>(ci: &'a str, name: &str) -> Vec<&'a str> {
    let mut lines = ci.lines().skip_while(|l| *l != format!("  {name}:"));
    let mut out: Vec<&str> = lines.next().into_iter().collect();
    out.extend(
        lines.take_while(|l| !(l.starts_with("  ") && !l.starts_with("   ") && l.ends_with(':'))),
    );
    out
}

// req: ENG-PLAT-004
#[test]
fn a_windows_runner_builds_and_tests_the_workspace_natively() {
    let ci = ci();
    let windows = job(&ci, "windows");
    assert!(!windows.is_empty(), "no windows job");
    let has = |text: &str| windows.iter().any(|l| l.contains(text));
    assert!(has("runs-on: windows-latest"));
    // The native build covers the engine and the test game: every workspace member.
    assert!(has("cargo build --workspace --all-targets"));
    assert!(has("cargo nextest run --workspace"));
    // Its parts are all the slices the tests are cut into.
    assert!(has("part: [1, 2]"));
    assert!(has("--partition slice:${{ matrix.part }}/2"));
    // The tests that job leaves out run in one of their own.
    assert!(has("-E 'not binary(compile_fail)'"));
    let compile_fail = job(&ci, "windows-compile-fail");
    assert!(
        compile_fail
            .iter()
            .any(|l| l.contains("cargo nextest run") && l.contains("-p compile-fail"))
    );
    // SDL comes from the pinned, hash-checked package.
    assert!(has("tools/fetch-sdl.ps1"));
    // CI runs on every push to main, so a change that breaks only Windows fails it.
    assert!(ci.contains("branches: [main]"));
}

// req: ENG-PLAT-003
#[test]
fn the_windows_job_offers_the_test_game_for_download() {
    let ci = ci();
    let windows = job(&ci, "windows");
    let at = |text: &str| {
        windows
            .iter()
            .position(|l| l.contains(text))
            .unwrap_or_else(|| panic!("the windows job lacks `{text}`"))
    };
    // The executable, its PDB, SDL, and the content.
    let gather = at("Copy-Item target/debug/testgame.exe, target/debug/testgame.pdb, $sdl");
    let content = at("Copy-Item games/testgame/content");
    let upload = at("uses: actions/upload-artifact@");
    assert!(at("- name: Build") < gather && gather < upload && content < upload);
    at("if-no-files-found: error");
}

// req: ENG-PHYS-001
#[test]
fn ci_checks_the_physics_public_api_on_a_pinned_nightly() {
    let ci = ci();
    let job = job(&ci, "linux-static");
    assert!(
        job.iter()
            .any(|l| l.contains("nix develop .#public-api --command tools/public-api.sh")),
        "the linux-static job doesn't run the public API check"
    );
    // The nightly sits in a shell of its own, pinned to a date; the engine stays on stable.
    let flake = read("flake.nix");
    let shell: String = flake
        .lines()
        .skip_while(|l| !l.contains("public-api = pkgs.mkShell"))
        .take(8)
        .collect();
    assert!(
        shell.contains("rust-bin.nightly.\"20"),
        "no dated nightly: {shell}"
    );
    assert!(shell.contains("cargo-public-api"));
    assert!(!read("rust-toolchain.toml").contains("nightly"));
    // The check reads the physics crate's API and fails on any path into the three crates.
    let script = read("tools/public-api.sh");
    assert!(script.contains("cargo public-api --package mudwright-physics"));
    for name in ["rapier3d", "parry3d", "mudwright_navigation"] {
        assert!(script.contains(name), "the check misses {name}");
    }
}

/// CI runs `just gate` as separate jobs, so a check added to the gate must be in one of them.
#[test]
fn ci_runs_both_halves_of_the_gate_and_the_device_tests() {
    let justfile = read("justfile");
    assert!(
        justfile.lines().any(|l| l == "gate: static test"),
        "the gate has other parts than CI's jobs"
    );
    let ci = ci();
    let half = job(&ci, "linux-static");
    assert!(half.iter().any(|l| l.contains("--command just static")));
    let linux = job(&ci, "linux");
    let has = |text: &str| linux.iter().any(|l| l.contains(text));
    assert!(has("tests: [test, test-devices]"));
    assert!(has("slice: [1/2, 2/2]") && has("TEST_SLICE: ${{ matrix.slice }}"));
    assert!(has("--command just ${{ matrix.tests }}"));
}
