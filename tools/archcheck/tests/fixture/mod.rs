//! Small workspaces written to a temporary directory, for checks over crates that don't
//! exist in this workspace yet.

use std::path::{Path, PathBuf};
use std::process::Command;

use archcheck::Workspace;

/// A fixture workspace with members under `crates/` and `tools/`.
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
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\nexclude = [\"vendor\"]\n",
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
    /// dependencies, as (section, crate name) pairs. A name `vendor/x` is the third-party
    /// crate `x` from [`Fixture::vendor`]; other names are members.
    pub fn krate(&self, name: &str, decl: &str, deps: &[(&str, &str)]) {
        let head = format!("[package.metadata.mudwright]\n{decl}\n");
        self.package(&format!("crates/{name}"), name, &head, deps);
    }

    /// A workspace tool under `tools/`, declared `kind = "tool"`; members refer to it as
    /// `tools/<name>`.
    pub fn tool(&self, name: &str, deps: &[(&str, &str)]) {
        self.file(
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\", \"tools/*\"]\nexclude = [\"vendor\"]\n",
        );
        let head = "[package.metadata.mudwright]\nkind = \"tool\"\n";
        self.package(&format!("tools/{name}"), name, head, deps);
    }

    /// A third-party crate outside the workspace, with a `links` key if given, and these
    /// dependencies on other third-party crates, as (section, crate name) pairs.
    pub fn vendor(&self, name: &str, links: Option<&str>, deps: &[(&str, &str)]) {
        let deps: Vec<(&str, String)> = deps
            .iter()
            .map(|(s, d)| (*s, format!("vendor/{d}")))
            .collect();
        let deps: Vec<(&str, &str)> = deps.iter().map(|(s, d)| (*s, d.as_str())).collect();
        let head = links
            .map(|l| format!("links = \"{l}\"\n"))
            .unwrap_or_default();
        self.package(&format!("vendor/{name}"), name, &head, &deps);
        if links.is_some() {
            self.file(&format!("vendor/{name}/build.rs"), "fn main() {}\n");
        }
    }

    fn package(&self, dir: &str, name: &str, head: &str, deps: &[(&str, &str)]) {
        let mut manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{head}"
        );
        let mut sections: Vec<&str> = deps.iter().map(|(s, _)| *s).collect();
        sections.dedup();
        for section in sections {
            manifest.push_str(&format!("\n[{section}]\n"));
            for (_, dep) in deps.iter().filter(|(s, _)| *s == section) {
                let (key, path) = match (dep.strip_prefix("vendor/"), dep.strip_prefix("tools/")) {
                    (Some(v), _) => (v, self.root.join("vendor").join(v)),
                    (_, Some(t)) => (t, self.root.join("tools").join(t)),
                    _ => (*dep, self.root.join("crates").join(dep)),
                };
                let path = path.display().to_string().replace('\\', "/");
                manifest.push_str(&format!("{key} = {{ path = \"{path}\" }}\n"));
            }
        }
        self.file(&format!("{dir}/Cargo.toml"), &manifest);
        self.file(&format!("{dir}/src/lib.rs"), "");
    }

    /// Runs `cargo metadata` on the fixture.
    pub fn load(&self) -> Workspace {
        Workspace::load(&self.root.join("Cargo.toml")).expect("fixture loads")
    }

    /// Runs `cargo metadata` on the fixture, resolved for one target.
    pub fn load_for(&self, target: &str) -> Workspace {
        Workspace::load_for(&self.root.join("Cargo.toml"), Some(target)).expect("fixture loads")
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
