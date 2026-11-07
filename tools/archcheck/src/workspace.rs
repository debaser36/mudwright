//! The workspace as `cargo metadata` describes it: packages, their declarations, and the
//! resolved dependency graph.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// What a crate declares under `[package.metadata.mudwright]` (ENG-ARCH, Crate layering).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decl {
    /// An engine crate in this layer.
    Layer(u64),
    /// A game crate (`kind = "game"`).
    Game,
    /// A workspace tool (`kind = "tool"`), such as this checker.
    Tool,
    /// No declaration.
    Missing,
    /// A declaration that doesn't parse; the text says why.
    Invalid(String),
}

/// A dependency kind, as Cargo names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DepKind {
    /// `[dependencies]`.
    Normal,
    /// `[dev-dependencies]`.
    Dev,
    /// `[build-dependencies]`.
    Build,
}

/// One package of the resolved graph, in the workspace or not.
#[derive(Clone, Debug)]
pub struct Package {
    /// Package name.
    pub name: String,
    /// Directory holding its `Cargo.toml`.
    pub dir: PathBuf,
    /// The declaration; `Missing` for packages outside the workspace.
    pub decl: Decl,
    /// Features, each with what it enables.
    pub features: BTreeMap<String, Vec<String>>,
    /// Source file of the library target, if it has one.
    pub lib_src: Option<PathBuf>,
    /// The `links` key.
    pub links: Option<String>,
    /// Dependencies as the manifest declares them.
    pub declared: Vec<DeclaredDep>,
}

/// A dependency as a manifest declares it.
#[derive(Clone, Debug)]
pub struct DeclaredDep {
    /// Name of the package depended on.
    pub name: String,
    /// The name it is used under: the rename, or the package name.
    pub key: String,
    /// Its kind.
    pub kind: DepKind,
    /// Whether it is optional.
    pub optional: bool,
    /// Whether it uses the dependency's default features.
    pub default_features: bool,
    /// Features it enables in the dependency.
    pub features: Vec<String>,
}

/// The workspace and its resolved dependency graph.
#[derive(Clone, Debug)]
pub struct Workspace {
    /// Workspace root directory.
    pub root: PathBuf,
    /// Every package of the graph, by package ID.
    pub packages: BTreeMap<String, Package>,
    /// IDs of the workspace members.
    pub members: BTreeSet<String>,
    /// Direct dependencies of each package: dependency ID and the kinds it is used as.
    pub deps: BTreeMap<String, Vec<(String, BTreeSet<DepKind>)>>,
}

impl Workspace {
    /// Runs `cargo metadata` on the workspace whose root manifest is `manifest`, with the
    /// graph resolved for all targets.
    pub fn load(manifest: &Path) -> Result<Workspace, String> {
        Self::load_for(manifest, None)
    }

    /// Like [`Workspace::load`], with the graph resolved for one target triple, or for all.
    pub fn load_for(manifest: &Path, target: Option<&str>) -> Result<Workspace, String> {
        let mut cmd = Command::new(cargo());
        cmd.args(["metadata", "--format-version", "1", "--manifest-path"])
            .arg(manifest);
        if let Some(target) = target {
            cmd.args(["--filter-platform", target]);
        }
        let out = cmd
            .output()
            .map_err(|e| format!("can't run cargo metadata: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "cargo metadata failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let json: Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("cargo metadata printed invalid JSON: {e}"))?;
        Self::from_metadata(&json)
    }

    /// Builds the model from `cargo metadata` output.
    pub fn from_metadata(json: &Value) -> Result<Workspace, String> {
        let missing = |what: &str| format!("cargo metadata output has no {what}");
        let root = PathBuf::from(
            json["workspace_root"]
                .as_str()
                .ok_or_else(|| missing("root"))?,
        );
        let members: BTreeSet<String> = json["workspace_members"]
            .as_array()
            .ok_or_else(|| missing("members"))?
            .iter()
            .filter_map(|m| m.as_str().map(str::to_owned))
            .collect();
        let mut packages = BTreeMap::new();
        for p in json["packages"]
            .as_array()
            .ok_or_else(|| missing("packages"))?
        {
            let id = p["id"].as_str().ok_or_else(|| missing("package ID"))?;
            let manifest = PathBuf::from(p["manifest_path"].as_str().unwrap_or_default());
            let lib_src = p["targets"].as_array().into_iter().flatten().find_map(|t| {
                let is_lib = t["kind"].as_array().into_iter().flatten().any(|k| {
                    matches!(
                        k.as_str(),
                        Some("lib" | "rlib" | "proc-macro" | "staticlib")
                    )
                });
                is_lib.then(|| PathBuf::from(t["src_path"].as_str().unwrap_or_default()))
            });
            let package = Package {
                name: p["name"].as_str().unwrap_or_default().to_owned(),
                dir: manifest.parent().map(Path::to_path_buf).unwrap_or_default(),
                decl: if members.contains(id) {
                    parse_decl(&p["metadata"]["mudwright"])
                } else {
                    Decl::Missing
                },
                features: p["features"]
                    .as_object()
                    .map(|f| f.iter().map(|(k, v)| (k.clone(), strings(v))).collect())
                    .unwrap_or_default(),
                lib_src,
                links: p["links"].as_str().map(str::to_owned),
                declared: p["dependencies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|d| {
                        let name = d["name"].as_str().unwrap_or_default().to_owned();
                        DeclaredDep {
                            key: d["rename"].as_str().unwrap_or(&name).to_owned(),
                            name,
                            kind: dep_kind(&d["kind"]),
                            optional: d["optional"].as_bool().unwrap_or(false),
                            default_features: d["uses_default_features"].as_bool().unwrap_or(true),
                            features: strings(&d["features"]),
                        }
                    })
                    .collect(),
            };
            packages.insert(id.to_owned(), package);
        }
        let mut deps = BTreeMap::new();
        for node in json["resolve"]["nodes"]
            .as_array()
            .ok_or_else(|| missing("resolve graph"))?
        {
            let id = node["id"].as_str().ok_or_else(|| missing("node ID"))?;
            let mut edges = Vec::new();
            for d in node["deps"].as_array().into_iter().flatten() {
                let kinds = d["dep_kinds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|k| dep_kind(&k["kind"]))
                    .collect();
                edges.push((d["pkg"].as_str().unwrap_or_default().to_owned(), kinds));
            }
            deps.insert(id.to_owned(), edges);
        }
        Ok(Workspace {
            root,
            packages,
            members,
            deps,
        })
    }

    /// The package with this ID.
    pub fn package(&self, id: &str) -> Option<&Package> {
        self.packages.get(id)
    }

    /// Workspace members as (ID, package), in ID order.
    pub fn member_packages(&self) -> impl Iterator<Item = (&str, &Package)> {
        self.members
            .iter()
            .filter_map(|id| Some((id.as_str(), self.packages.get(id)?)))
    }

    /// The ID of the workspace member with this name.
    pub fn member_named(&self, name: &str) -> Option<&str> {
        self.member_packages()
            .find(|(_, p)| p.name == name)
            .map(|(id, _)| id)
    }

    /// Direct dependencies of a package.
    pub fn deps_of(&self, id: &str) -> &[(String, BTreeSet<DepKind>)] {
        self.deps.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    /// Every package reachable from `id` over dependencies of any kind, without `id` itself.
    pub fn reachable(&self, id: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut stack = vec![id.to_owned()];
        while let Some(next) = stack.pop() {
            for (dep, _) in self.deps_of(&next) {
                if seen.insert(dep.clone()) {
                    stack.push(dep.clone());
                }
            }
        }
        seen.remove(id);
        seen
    }
}

/// The Cargo binary running this process, or `cargo` from the path.
pub fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

fn dep_kind(v: &Value) -> DepKind {
    match v.as_str() {
        Some("dev") => DepKind::Dev,
        Some("build") => DepKind::Build,
        _ => DepKind::Normal,
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

fn parse_decl(v: &Value) -> Decl {
    let Some(table) = v.as_object() else {
        return Decl::Missing;
    };
    match (table.get("layer"), table.get("kind")) {
        (Some(layer), None) => match layer.as_u64() {
            Some(n) => Decl::Layer(n),
            None => Decl::Invalid(format!("layer {layer} is not a non-negative integer")),
        },
        (None, Some(kind)) => match kind.as_str() {
            Some("game") => Decl::Game,
            Some("tool") => Decl::Tool,
            _ => Decl::Invalid(format!("kind {kind} is neither \"game\" nor \"tool\"")),
        },
        (Some(_), Some(_)) => Decl::Invalid("declares both a layer and a kind".into()),
        (None, None) => Decl::Missing,
    }
}
