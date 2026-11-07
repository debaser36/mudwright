//! Panic strategy of build profiles and the profiles build commands use (ENG-ARCH-011).

use std::collections::BTreeMap;

/// Profiles Cargo defines itself, with the profile each inherits from.
const BUILT_IN: [(&str, Option<&str>); 4] = [
    ("dev", None),
    ("release", None),
    ("test", Some("dev")),
    ("bench", Some("release")),
];

/// Test profiles: they unwind whatever they say, as Cargo requires, so no game build may use
/// them.
const TEST_PROFILES: [&str; 2] = ["test", "bench"];

/// Cargo subcommands that build something runnable.
const BUILD_COMMANDS: [&str; 6] = ["build", "b", "run", "r", "rustc", "install"];

/// The panic strategy of every profile in the root manifest, after `inherits`.
/// `Err` holds problems with the manifest itself.
pub fn panic_strategies(manifest: &str) -> Result<BTreeMap<String, String>, Vec<String>> {
    let table: toml::Table = manifest
        .parse()
        .map_err(|e| vec![format!("root Cargo.toml doesn't parse: {e}")])?;
    let declared = table
        .get("profile")
        .and_then(|p| p.as_table())
        .cloned()
        .unwrap_or_default();
    let mut names: Vec<String> = BUILT_IN.iter().map(|(n, _)| (*n).to_owned()).collect();
    names.extend(
        declared
            .keys()
            .filter(|k| !BUILT_IN.iter().any(|(n, _)| n == k))
            .cloned(),
    );
    let mut out = BTreeMap::new();
    let mut errors = Vec::new();
    for name in names {
        let mut current = name.clone();
        let mut chain = vec![current.clone()];
        let strategy = loop {
            let own = declared.get(&current).and_then(|p| p.as_table());
            if let Some(panic) = own.and_then(|p| p.get("panic")) {
                break panic.as_str().unwrap_or("invalid").to_owned();
            }
            let built_in = BUILT_IN
                .iter()
                .find(|(n, _)| *n == current)
                .map(|(_, i)| *i);
            let parent = match (own.and_then(|p| p.get("inherits")), built_in) {
                (Some(parent), _) => parent.as_str().map(str::to_owned),
                (None, Some(parent)) => parent.map(str::to_owned),
                (None, None) => {
                    errors.push(format!("profile {name}: custom profile without `inherits`"));
                    break "unwind".to_owned();
                }
            };
            match parent {
                Some(parent) if !chain.contains(&parent) => {
                    chain.push(parent.clone());
                    current = parent;
                }
                Some(_) => {
                    errors.push(format!("profile {name}: `inherits` forms a cycle"));
                    break "unwind".to_owned();
                }
                None => break "unwind".to_owned(),
            }
        };
        out.insert(name, strategy);
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// The dev, release, and every custom profile abort on panic.
pub fn check_profiles(manifest: &str) -> Vec<String> {
    match panic_strategies(manifest) {
        Err(errors) => errors,
        Ok(strategies) => strategies
            .iter()
            .filter(|(name, panic)| !TEST_PROFILES.contains(&name.as_str()) && *panic != "abort")
            .map(|(name, panic)| format!("profile {name} has panic = \"{panic}\", not \"abort\""))
            .collect(),
    }
}

/// Every Cargo build command in `text` (a justfile or a CI workflow) uses a profile that
/// aborts on panic. `file` names the text in messages.
pub fn check_build_commands(manifest: &str, file: &str, text: &str) -> Vec<String> {
    let strategies = panic_strategies(manifest).unwrap_or_default();
    let mut out = Vec::new();
    for (line_no, line) in logical_lines(text) {
        let tokens: Vec<&str> = line
            .split_whitespace()
            .map(|t| t.trim_matches(|c| c == '"' || c == '\'' || c == '`'))
            .collect();
        for (i, token) in tokens.iter().enumerate() {
            let program = token.rsplit(['/', '\\']).next().unwrap_or_default();
            let program = program.strip_suffix(".exe").unwrap_or(program);
            if !matches!(program, "cargo" | "cargo-xwin" | "cargo-zigbuild") {
                continue;
            }
            let mut rest = tokens[i + 1..].iter().copied();
            let mut sub = next_word(&mut rest);
            if sub == "xwin" || sub == "zigbuild" {
                sub = next_word(&mut rest);
            }
            if !BUILD_COMMANDS.contains(&sub) {
                continue;
            }
            let args: Vec<&str> = rest
                .take_while(|t| !matches!(*t, "&&" | "||" | ";" | "|"))
                .collect();
            let profile = profile_of(&args);
            let aborts = !TEST_PROFILES.contains(&profile.as_str())
                && strategies.get(&profile).is_some_and(|p| p == "abort");
            if !aborts {
                out.push(format!(
                    "{file}:{line_no}: `cargo {sub}` uses profile {profile}, which doesn't abort on panic"
                ));
            }
        }
    }
    out
}

/// Cargo's global options that take a value as the next word.
const GLOBAL_OPTIONS_WITH_VALUE: [&str; 5] = ["-Z", "-C", "--config", "--color", "--manifest-path"];

/// The next word that is neither a `+toolchain` nor a global option (with its value).
fn next_word<'a>(words: &mut impl Iterator<Item = &'a str>) -> &'a str {
    while let Some(word) = words.next() {
        if GLOBAL_OPTIONS_WITH_VALUE.contains(&word) {
            words.next();
        } else if !word.starts_with('+') && !word.starts_with('-') {
            return word;
        }
    }
    ""
}

/// `panic` settings of profiles in a Cargo configuration file (`.cargo/config.toml`), which
/// override the manifest's: each must be `abort`.
pub fn check_config_profiles(file: &str, config: &str) -> Vec<String> {
    let table: toml::Table = match config.parse() {
        Ok(t) => t,
        Err(e) => return vec![format!("{file} doesn't parse: {e}")],
    };
    let profiles = table
        .get("profile")
        .and_then(|p| p.as_table())
        .cloned()
        .unwrap_or_default();
    profiles
        .iter()
        .filter_map(|(name, p)| Some((name, p.get("panic")?.as_str().unwrap_or("invalid"))))
        .filter(|(name, panic)| !TEST_PROFILES.contains(&name.as_str()) && *panic != "abort")
        .map(|(name, panic)| {
            format!("{file}: profile {name} has panic = \"{panic}\", not \"abort\"")
        })
        .collect()
}

/// The profile named by a build command's arguments.
fn profile_of(args: &[&str]) -> String {
    let mut profile = "dev".to_owned();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "--release" | "-r" => profile = "release".to_owned(),
            "--profile" => profile = iter.next().copied().unwrap_or_default().to_owned(),
            a if a.starts_with("--profile=") => profile = a["--profile=".len()..].to_owned(),
            _ => {}
        }
    }
    profile
}

/// Lines with backslash continuations joined, each with the number of its first line.
fn logical_lines(text: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut continued = false;
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim_end();
        let (body, more) = match trimmed.strip_suffix('\\') {
            Some(body) => (body, true),
            None => (trimmed, false),
        };
        match out.last_mut() {
            Some((_, last)) if continued => {
                last.push(' ');
                last.push_str(body);
            }
            _ => out.push((n + 1, body.to_owned())),
        }
        continued = more;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[profile.dev]
panic = "abort"

[profile.release]
panic = "abort"

[profile.dist]
inherits = "release"
lto = true
"#;

    // req: ENG-ARCH-011
    #[test]
    fn dev_release_and_custom_profiles_must_abort() {
        assert!(
            check_profiles(GOOD).is_empty(),
            "{:?}",
            check_profiles(GOOD)
        );
        let errors = check_profiles("");
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("profile dev")));
        assert!(errors.iter().any(|e| e.contains("profile release")));
        let custom = format!("{GOOD}\n[profile.fast]\ninherits = \"dev\"\npanic = \"unwind\"\n");
        assert_eq!(
            check_profiles(&custom),
            ["profile fast has panic = \"unwind\", not \"abort\""]
        );
        let inherited =
            "[profile.dev]\npanic = \"abort\"\n[profile.prof]\ninherits = \"release\"\n";
        let errors = check_profiles(inherited);
        assert!(
            errors.iter().any(|e| e.contains("profile prof")),
            "{errors:?}"
        );
        assert!(
            check_profiles("[profile.x]\nopt-level = 1\n")
                .iter()
                .any(|e| e.contains("without"))
        );
    }

    // req: ENG-ARCH-011
    #[test]
    fn build_commands_must_use_an_aborting_profile() {
        let manifest = format!("{GOOD}\n[profile.loose]\ninherits = \"dev\"\npanic = \"unwind\"\n");
        let ok = "build:\n    cargo build --workspace\n    cargo run -p testgame --release\n    \
                  cargo build --profile dist && cargo nextest run --cargo-profile test\n    \
                  cargo +stable build --profile=dist\n    cargo test --release\n";
        assert!(check_build_commands(&manifest, "justfile", ok).is_empty());
        let bad = "run: cargo build \\\n  --profile loose -p testgame\n  - run: cargo build --profile test\n";
        let errors = check_build_commands(&manifest, "ci.yml", bad);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors[0].starts_with("ci.yml:1: `cargo build` uses profile loose"),
            "{errors:?}"
        );
        assert!(
            errors[1].starts_with("ci.yml:3: `cargo build` uses profile test"),
            "{errors:?}"
        );
        assert_eq!(check_build_commands("", "justfile", "cargo build").len(), 1);
        let hidden = "cargo --locked build --profile test\ncargo -Z unstable-options build --profile loose\n\
                      cargo-xwin build --profile loose\n/usr/bin/cargo --color always run --profile test\n\
                      cargo --config x=1 build --release\n";
        let errors = check_build_commands(&manifest, "ci.yml", hidden);
        assert_eq!(errors.len(), 4, "{errors:?}");
        let config = "[profile.dev]\npanic = \"unwind\"\n[profile.release]\nopt-level = 3\n";
        assert_eq!(
            check_config_profiles(".cargo/config.toml", config),
            [".cargo/config.toml: profile dev has panic = \"unwind\", not \"abort\""]
        );
    }
}
