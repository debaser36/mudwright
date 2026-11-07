//! Small workspaces written to a temporary directory, for checks over crates that don't
//! exist in this workspace yet.

use std::path::{Path, PathBuf};
use std::process::Command;

use archcheck::Workspace;

/// A fixture workspace with members under `crates/`.
pub struct Fixture {
    pub root: PathBuf,
}

impl Fixture {
    /// An empty workspace; `name` must be unique among the tests.
    pub fn new(name: &str) -> Fixture {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("archcheck")
            .join(name);
        let _ = std::fs::remove_dir_all(&root);
        let fixture = Fixture { root };
        fixture.file(
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
        );
        fixture
    }

    /// Writes a file, creating its directory.
    pub fn file(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().expect("a file path has a parent"))
            .expect("create fixture directory");
        std::fs::write(path, text).expect("write fixture file");
    }

    /// A member crate with this metadata declaration (such as `layer = 1`) and these
    /// dependencies on other members, as (section, crate name) pairs.
    pub fn krate(&self, name: &str, decl: &str, deps: &[(&str, &str)]) {
        let mut manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [package.metadata.mudwright]\n{decl}\n"
        );
        for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
            let in_section: Vec<_> = deps.iter().filter(|(s, _)| *s == section).collect();
            if !in_section.is_empty() {
                manifest.push_str(&format!("\n[{section}]\n"));
                for (_, dep) in in_section {
                    manifest.push_str(&format!("{dep} = {{ path = \"../{dep}\" }}\n"));
                }
            }
        }
        self.file(&format!("crates/{name}/Cargo.toml"), &manifest);
        self.file(&format!("crates/{name}/src/lib.rs"), "");
    }

    /// Runs `cargo metadata` on the fixture.
    pub fn load(&self) -> Workspace {
        Workspace::load(&self.root.join("Cargo.toml")).expect("fixture loads")
    }

    /// Runs Cargo in the fixture with its own target directory: whether it succeeded, and
    /// its standard error.
    pub fn cargo(&self, args: &[&str]) -> (bool, String) {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = Command::new(cargo)
            .args(args)
            .env("CARGO_TARGET_DIR", self.root.join("target"))
            .current_dir(&self.root)
            .output()
            .expect("run cargo");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}
