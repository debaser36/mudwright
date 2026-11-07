//! Checks of the CI configuration that ENG-PLAT names.

use std::path::Path;

fn ci() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/ci.yml");
    std::fs::read_to_string(path).expect("the CI workflow exists")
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
    // SDL comes from the pinned, hash-checked package.
    assert!(has("tools/fetch-sdl.ps1"));
    // CI runs on every push to main, so a change that breaks only Windows fails it.
    assert!(ci.contains("branches: [main]"));
}
