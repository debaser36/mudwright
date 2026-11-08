use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_content::{
    ContentError, CookFailure, LogicRegistry, Validated, cook_content_mode, validate,
};

use super::*;

struct Boxes;

impl BoundsSource for Boxes {
    fn asset(&self, path: &str) -> Option<Aabb> {
        (path == "rocks/big.glb").then(|| Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0)))
    }
    fn entry(&self, id: &str) -> Option<Aabb> {
        (id == "crate").then(|| Aabb::new(Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)))
    }
}

fn kinds_with(derive: Option<IdFn>) -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    match derive {
        Some(d) => register_world_kinds_with(&mut kinds, Arc::new(Boxes), d),
        None => register_world_kinds(&mut kinds, Arc::new(Boxes)),
    }
    kinds
}

const REGION: &str = "[[region]]\nid = \"vale\"\n";

fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut out = vec![("regions.toml".to_owned(), REGION.to_owned())];
    out.extend(list.iter().map(|(f, t)| ((*f).to_owned(), (*t).to_owned())));
    out
}

fn load(list: &[(&str, &str)]) -> Validated {
    validate(&files(list), &kinds_with(None), &LogicRegistry::new())
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-world-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The errors at load time, after checking that cook mode reports the same and writes
/// nothing.
fn errors_with(kinds: &KindRegistry, list: &[(&str, &str)]) -> Vec<ContentError> {
    let loaded = validate(&files(list), kinds, &LogicRegistry::new()).errors;
    let root = Dir::new();
    for (f, t) in files(list) {
        std::fs::write(root.0.join(f), t).unwrap();
    }
    let out = Dir::new();
    let package = out.0.join("content.mwpk");
    match cook_content_mode(&root.0, kinds, &LogicRegistry::new(), &package) {
        Err(CookFailure::Invalid(cooked)) => assert_eq!(cooked, loaded),
        Ok(_) => assert!(loaded.is_empty(), "the cook passed: {loaded:?}"),
        Err(e) => panic!("{e}"),
    }
    assert_eq!(package.exists(), loaded.is_empty());
    loaded
}

fn errors(list: &[(&str, &str)]) -> Vec<ContentError> {
    errors_with(&kinds_with(None), list)
}

const SQUARE: &str = "[[place]]\nid = \"square\"\nregion = \"vale\"\nscenery = [{ position = [0, 0, 0], asset = \"rocks/big.glb\" }]\nentities = [{ id = \"box\", position = [10, 0, 0], defines = \"crate\" }]\n";

#[test]
fn a_valid_place_passes() {
    assert!(errors(&[("p.toml", SQUARE)]).is_empty());
}

// req: ENG-WORLD-006
#[test]
fn anything_placed_outside_the_bound_is_invalid_naming_the_location() {
    let text = "[[place]]\nid = \"square\"\nregion = \"vale\"\nscenery = [\n  { position = [0, 0, -4001], asset = \"rocks/big.glb\" },\n]\nentities = [\n  { id = \"box\", position = [4001, 0, 0] },\n]\n";
    let e = errors(&[("p.toml", text)]);
    assert_eq!(e.len(), 2, "{e:?}");
    let shown: Vec<String> = e.iter().map(ToString::to_string).collect();
    assert!(
        shown[0].contains("p.toml, line 5") && shown[0].contains("z = -4001"),
        "{}",
        shown[0]
    );
    assert!(
        shown[1].contains("p.toml, line 8") && shown[1].contains("`box`"),
        "{}",
        shown[1]
    );
    // 4000 m is inside.
    let edge = text.replace("4001", "4000");
    assert!(errors(&[("p.toml", &edge)]).is_empty());
}

// req: ENG-WORLD-008
#[test]
fn an_areas_bounds_grow_to_hold_the_whole_box_of_a_moved_entity() {
    let entry = |text: &str| {
        let v = load(&[("p.toml", text)]);
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        v.get(PLACE_KIND, "square").unwrap().entry.clone()
    };
    let before = area_bounds(&entry(SQUARE), &Boxes).unwrap();
    assert_eq!(
        before,
        Aabb::new(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(10.5, 1.0, 1.0))
    );
    // The entity moved 50 m past the area's edge.
    let moved = SQUARE.replace("[10, 0, 0]", "[60.5, 0, 0]");
    let after = area_bounds(&entry(&moved), &Boxes).unwrap();
    assert_eq!(
        after,
        Aabb::new(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(61.0, 1.0, 1.0))
    );
    // A rotated, scaled item's box turns with it.
    let turned = SQUARE.replace(
        "{ position = [0, 0, 0], asset",
        "{ position = [0, 0, 0], rotation = [0, 90, 0], scale = 2, asset",
    );
    let b = area_bounds(&entry(&turned), &Boxes).unwrap();
    assert!(
        (b.min - Vec3::new(-2.0, -2.0, -2.0)).abs().max_element() < 1e-4,
        "{b:?}"
    );
}

// req: ENG-WORLD-038
#[test]
fn an_empty_place_is_invalid_unless_always_loaded() {
    let empty = "[[place]]\nid = \"nothing\"\nregion = \"vale\"\n";
    let e = errors(&[("p.toml", empty)]);
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].location.entry(), "nothing");
    let always = format!("{empty}always_loaded = true\n");
    assert!(errors(&[("p.toml", &always)]).is_empty());
}

// req: ENG-WORLD-046
#[test]
fn a_view_distance_must_be_positive_and_within_the_bound() {
    for bad in ["0", "5000", "-3"] {
        let region = format!("[[region]]\nid = \"far\"\nview_distance = {bad}\n");
        let e = errors(&[("r2.toml", &region)]);
        assert_eq!(e.len(), 1, "{bad}");
        assert_eq!(e[0].location.entry(), "far");
    }
    let v = load(&[]);
    assert_eq!(
        view_distance(&v.get(REGION_KIND, "vale").unwrap().entry),
        250.0
    );
}

// req: ENG-ARCH-020
#[test]
fn entity_names_are_unique_within_a_place() {
    let text = "[[place]]\nid = \"square\"\nregion = \"vale\"\nentities = [\n  { id = \"door\", position = [0, 0, 0] },\n  { id = \"door\", position = [1, 0, 0] },\n]\n";
    let e = errors(&[("p.toml", text)]);
    assert_eq!(e.len(), 1, "{e:?}");
    let shown = e[0].to_string();
    assert!(
        shown.contains("line 6") && shown.contains("line 5"),
        "{shown}"
    );
}

// req: ENG-ARCH-032
#[test]
fn colliding_placed_ids_are_invalid_naming_both() {
    let a = "[[place]]\nid = \"square\"\nregion = \"vale\"\nentities = [{ id = \"door\", position = [0, 0, 0] }]\n";
    let b = "[[place]]\nid = \"cellar\"\nregion = \"vale\"\nentities = [{ id = \"hatch\", position = [0, -5, 0] }]\n";
    assert!(errors(&[("a.toml", a), ("b.toml", b)]).is_empty());
    // The test hook forces every derivation to one ID.
    let kinds = kinds_with(Some(Arc::new(|_, _| 42 | crate::PLACED_BIT)));
    let e = errors_with(&kinds, &[("a.toml", a), ("b.toml", b)]);
    assert_eq!(e.len(), 2, "{e:?}");
    for err in &e {
        assert!(
            err.message.contains("`square#door`") && err.message.contains("`cellar#hatch`"),
            "{err}"
        );
    }
}

#[test]
fn a_parent_must_be_another_entity_of_the_place() {
    let text = "[[place]]\nid = \"square\"\nregion = \"vale\"\nentities = [\n  { id = \"cart\", position = [0, 0, 0] },\n  { id = \"wheel\", position = [1, 0, 0], parent = \"cart\" },\n  { id = \"lost\", position = [1, 0, 0], parent = \"nowhere\" },\n]\n";
    let e = errors(&[("p.toml", text)]);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].message.contains("`nowhere`"));
}

#[test]
fn a_transition_must_target_a_placed_entity_of_the_target_region() {
    let gate = "[[place]]\nid = \"square\"\nregion = \"vale\"\nentities = [{ id = \"gate\", position = [0, 0, 0], transition = { region = \"vale\", target = \"square#nowhere\" } }]\n";
    let e = errors(&[("p.toml", gate)]);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].message.contains("`square#nowhere`"));
    let fixed = gate.replace("square#nowhere", "square#gate");
    assert!(errors(&[("p.toml", &fixed)]).is_empty());
}
