//! The full profiler (ADR-0033): a release build links no profiler code (ENG-DIAG-022), and a
//! build with the profiler runs Tracy listening on localhost only, in on-demand mode, without
//! broadcast or its crash handler (ENG-DIAG-023).

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use crate::workspace::cargo;

/// The Tracy crates, which only a build with the profiler links.
pub const TRACY_CRATES: [&str; 2] = ["tracy-client", "tracy-client-sys"];

/// The span facade, which a release build may link only without a backend.
pub const PROFILING: &str = "profiling";

/// The features of a game that turn the profiler on: a development build's edit mode, and a
/// profiling build's own.
pub const PROFILER_FEATURES: [&str; 2] = ["editor", "profiler"];

/// The Tracy client's features a build with the profiler needs: Tracy on, recording only
/// while a viewer is connected, and reachable from the local machine only.
pub const TRACY_REQUIRED: [&str; 3] = ["enable", "ondemand", "only-localhost"];

/// The Tracy client's features no build may have: UDP broadcast, and a crash handler that
/// competes with the crash helper (ADR-0032).
pub const TRACY_FORBIDDEN: [&str; 2] = ["broadcast", "crash-handler"];

/// `cargo tree -p <game> --target all --prefix none` with `args`, and the game's `features`
/// (its default features without any).
fn tree(
    manifest: &Path,
    game: &str,
    features: Option<&str>,
    args: &[&str],
) -> Result<String, String> {
    let mut command = Command::new(cargo());
    command
        .args(["tree", "--manifest-path"])
        .arg(manifest)
        .args(["-p", game, "--target", "all", "--prefix", "none"])
        .args(args);
    if let Some(f) = features {
        command.args(["--features", f]);
    }
    let out = command
        .output()
        .map_err(|e| format!("can't run cargo tree: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo tree -p {game} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The release build of `game`, with its default features, links no Tracy crate, and the span
/// facade there has no backend, so its macros compile to nothing.
pub fn check_release_profiler(manifest: &Path, game: &str) -> Vec<String> {
    let mut out = Vec::new();
    match tree(manifest, game, None, &["-e", "normal"]) {
        Err(e) => out.push(e),
        Ok(tree) => out.extend(release_tracy(&tree, game)),
    }
    match tree(manifest, game, None, &["-e", "features", "-i", PROFILING]) {
        // A game whose graph has no span facade has no backend either.
        Err(e) if e.contains("did not match any packages") => {}
        Err(e) => out.push(e),
        Ok(tree) => out.extend(release_backend(&tree, game)),
    }
    out
}

fn release_tracy(tree: &str, game: &str) -> Vec<String> {
    let linked: BTreeSet<&str> = tree
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    TRACY_CRATES
        .iter()
        .filter(|krate| linked.contains(*krate))
        .map(|krate| format!("the release build of {game} links {krate}"))
        .collect()
}

fn release_backend(tree: &str, game: &str) -> Vec<String> {
    let prefix = format!("{PROFILING} feature \"profile-with-");
    let backends: BTreeSet<&str> = tree
        .lines()
        .filter_map(|l| l.strip_prefix(&prefix)?.split('"').next())
        .collect();
    backends
        .iter()
        .map(|b| {
            format!("the release build of {game} enables {PROFILING}'s profile-with-{b} backend")
        })
        .collect()
}

/// Each build of `game` with the profiler ([`PROFILER_FEATURES`], those the game has) gives
/// the Tracy client every required feature and no forbidden one.
pub fn check_profiler_features(
    manifest: &Path,
    game: &str,
    game_features: &BTreeSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for feature in PROFILER_FEATURES
        .iter()
        .filter(|f| game_features.contains(**f))
    {
        let args = ["-e", "features", "-i", TRACY_CRATES[1]];
        match tree(manifest, game, Some(feature), &args) {
            Err(e) => out.push(e),
            Ok(tree) => out.extend(tracy_features(&tree, game, feature)),
        }
    }
    out
}

fn tracy_features(tree: &str, game: &str, feature: &str) -> Vec<String> {
    let prefix = format!("{} feature \"", TRACY_CRATES[1]);
    let on: BTreeSet<&str> = tree
        .lines()
        .filter_map(|l| l.strip_prefix(&prefix)?.split('"').next())
        .collect();
    let build = format!("{game} with `{feature}`");
    let mut out: Vec<String> = TRACY_REQUIRED
        .iter()
        .filter(|f| !on.contains(**f))
        .map(|f| format!("{build}: Tracy lacks its `{f}` feature"))
        .collect();
    out.extend(
        TRACY_FORBIDDEN
            .iter()
            .filter(|f| on.contains(**f))
            .map(|f| format!("{build}: Tracy has its `{f}` feature")),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-DIAG-022
    #[test]
    fn a_release_graph_with_tracy_or_a_backend_is_reported() {
        let tree = "testgame v0.1.0\nprofiling v1.0.18\ntracy-client v0.18.4\nlog v0.4.0\n";
        assert_eq!(
            release_tracy(tree, "testgame"),
            ["the release build of testgame links tracy-client"]
        );
        assert!(release_tracy("testgame v0.1.0\nprofiling v1.0.18\n", "testgame").is_empty());
        let features = "profiling v1.0.18\nprofiling feature \"default\"\nprofiling feature \"profile-with-tracy\"\n";
        assert_eq!(
            release_backend(features, "testgame"),
            ["the release build of testgame enables profiling's profile-with-tracy backend"]
        );
        assert!(release_backend("profiling feature \"default\"\n", "testgame").is_empty());
    }

    // req: ENG-DIAG-023
    #[test]
    fn tracy_without_localhost_or_with_broadcast_is_reported() {
        let tree = |features: &[&str]| {
            features
                .iter()
                .map(|f| format!("tracy-client-sys feature \"{f}\"\n"))
                .collect::<String>()
        };
        assert!(
            tracy_features(
                &tree(&["enable", "ondemand", "only-localhost", "sampling"]),
                "g",
                "editor"
            )
            .is_empty()
        );
        assert_eq!(
            tracy_features(
                &tree(&["enable", "ondemand", "broadcast", "crash-handler"]),
                "g",
                "profiler"
            ),
            [
                "g with `profiler`: Tracy lacks its `only-localhost` feature",
                "g with `profiler`: Tracy has its `broadcast` feature",
                "g with `profiler`: Tracy has its `crash-handler` feature",
            ]
        );
    }
}
