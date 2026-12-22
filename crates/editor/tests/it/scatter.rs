//! The scenery scatter brush: a stroke's items, their spacing and ground, the commit that
//! adds them to the active place entry, its undo, and the erase mode (ENG-EDIT, Scenery
//! scatter brush).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use mudwright_content::{Entry, KindRegistry, ScatterPreset, parse_source};
use mudwright_core::math::{Vec2, Vec3};
use mudwright_editor::{Ground, Sources, Stroke, erase_commit, scatter, scatter_commit};
use mudwright_world::{NoBounds, register_world_kinds};

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir()
            .join("mudwright-editor-tests")
            .join(format!("scatter-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    kinds
}

fn entry(file: &str, text: &str, kind: &str, id: &str) -> Entry {
    let parsed = parse_source(file, text, &kinds());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    parsed
        .entries
        .into_iter()
        .find(|e| e.kind == kind && e.id == id)
        .unwrap()
}

const MEADOW: &str = "# The meadow.\n[[place]]\nid = \"meadow\"\nregion = \"vale\"\n\
                      scenery = [\n    { asset = \"houses/hut\", position = [0.0, 0.0, 0.0] },\n]\n";

fn preset(density: f32, spacing: f32) -> ScatterPreset {
    ScatterPreset {
        assets: vec![
            ("rocks/small".to_owned(), 3.0),
            ("rocks/big".to_owned(), 1.0),
        ],
        density,
        spacing,
        rotation: [0.0, 360.0],
        scale: [0.8, 1.2],
        sink: [0.0, 0.1],
        align: false,
        slope_limit: 90.0,
    }
}

fn flat(p: Vec2) -> Option<Ground> {
    Some(Ground {
        point: Vec3::new(p.x, 0.0, p.y),
        normal: Vec3::Y,
    })
}

/// A one-spot stroke over a circle of 100 m², off the hut.
fn hundred_square_meters() -> Stroke {
    Stroke {
        path: vec![Vec3::new(20.0, 0.0, 0.0)],
        radius: (100.0 / std::f32::consts::PI).sqrt(),
    }
}

fn scenery_count(text: &str) -> usize {
    let place = entry("meadow.toml", text, "place", "meadow");
    match &place.fields.get("scenery").unwrap().kind {
        mudwright_content::ValueKind::Array(items) => items.len(),
        _ => panic!("no scenery list"),
    }
}

// req: ENG-EDIT-023
#[test]
fn a_stroke_of_density_0_1_over_100_square_meters_adds_10_items_apart_and_one_undo_removes_them() {
    let stroke = hundred_square_meters();
    assert!((stroke.area() - 100.0).abs() < 1.0, "{}", stroke.area());
    let preset = preset(0.1, 1.5);
    let place = entry("meadow.toml", MEADOW, "place", "meadow");
    // Every seed: a new stroke scatters differently, but always within the bounds.
    let mut layouts = Vec::new();
    for seed in 0..100 {
        let items = scatter(&place, &preset, &stroke, seed, flat);
        assert!(
            (7..=13).contains(&items.len()),
            "seed {seed}: {}",
            items.len()
        );
        for (i, a) in items.iter().enumerate() {
            assert!(preset.has_asset(&a.asset));
            let p = Vec2::new(a.position.x, a.position.z);
            assert!(p.distance(Vec2::new(20.0, 0.0)) <= stroke.radius + 0.001);
            assert!(
                (-0.1..=0.0).contains(&a.position.y),
                "sunk {}",
                a.position.y
            );
            assert!((0.8..=1.2).contains(&a.scale));
            for b in &items[i + 1..] {
                let d = p.distance(Vec2::new(b.position.x, b.position.z));
                assert!(d >= 1.5, "seed {seed}: items {d} m apart");
            }
        }
        layouts.push(items);
    }
    assert_ne!(layouts[0], layouts[1]);

    // One commit adds them as scenery items of the place entry; the file's other text stays.
    let root = Root::new("stroke");
    fs::write(root.0.join("meadow.toml"), MEADOW).unwrap();
    let mut sources = Sources::new(&root.0);
    let items = &layouts[7];
    let commit = scatter_commit(&place, items).unwrap();
    sources.commit(&commit).unwrap();
    let text = root.read("meadow.toml");
    assert_eq!(scenery_count(&text), 1 + items.len());
    assert!(text.starts_with(&MEADOW[..MEADOW.len() - 2]), "{text}");
    assert_eq!(sources.undo_len(), 1);
    sources.undo().unwrap();
    assert_eq!(root.read("meadow.toml"), MEADOW);
}

#[test]
fn items_keep_the_spacing_to_painted_items_of_the_preset_and_stay_off_steep_or_missing_ground() {
    let stroke = hundred_square_meters();
    let painted = format!(
        "[[place]]\nid = \"meadow\"\nregion = \"vale\"\nscenery = [{}]\n",
        (0..5)
            .map(|i| format!(
                "{{ asset = \"rocks/big\", position = [{}.0, 0.0, 0.0] }}",
                16 + 2 * i
            ))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let place = entry("meadow.toml", &painted, "place", "meadow");
    let preset = preset(0.5, 1.0);
    for seed in 0..20 {
        for item in scatter(&place, &preset, &stroke, seed, flat) {
            for x in [16.0, 18.0, 20.0, 22.0, 24.0] {
                let d = Vec2::new(item.position.x, item.position.z).distance(Vec2::new(x, 0.0));
                assert!(d >= 1.0, "{d} m from the painted rock at {x}");
            }
        }
    }

    // West of x = 20 the ground is a 45° slope, and north of z = 0 there is none.
    let ground = |p: Vec2| {
        (p.y <= 0.0).then(|| Ground {
            point: Vec3::new(p.x, 0.0, p.y),
            normal: if p.x < 20.0 {
                Vec3::new(1.0, 1.0, 0.0).normalize()
            } else {
                Vec3::Y
            },
        })
    };
    let steep = ScatterPreset {
        slope_limit: 30.0,
        ..preset.clone()
    };
    let items = scatter(&place, &steep, &stroke, 3, ground);
    assert!(!items.is_empty());
    assert!(
        items
            .iter()
            .all(|i| i.position.x >= 20.0 && i.position.z <= 0.0)
    );
    // Aligned to a 45° slope, an item leans 45°.
    let aligned = ScatterPreset {
        align: true,
        rotation: [0.0, 0.0],
        ..preset
    };
    let items = scatter(&place, &aligned, &stroke, 3, ground);
    let leaning = items.iter().find(|i| i.position.x < 20.0).unwrap();
    assert_eq!(leaning.rotation, [0.0, 0.0, -45.0]);
}

#[test]
fn the_erase_mode_removes_the_presets_items_under_the_stroke_only() {
    const PAINTED: &str = "[[place]]\nid = \"meadow\"\nregion = \"vale\"\nscenery = [\n    \
                           { asset = \"rocks/small\", position = [20.0, 0.0, 0.0] },\n    \
                           { asset = \"houses/hut\", position = [21.0, 0.0, 0.0] },\n    \
                           { asset = \"rocks/big\", position = [22.0, 0.0, 1.0] },\n    \
                           { asset = \"rocks/big\", position = [40.0, 0.0, 0.0] },\n]\n";
    let place = entry("meadow.toml", PAINTED, "place", "meadow");
    let root = Root::new("erase");
    fs::write(root.0.join("meadow.toml"), PAINTED).unwrap();
    let mut sources = Sources::new(&root.0);
    let commit = erase_commit(&place, &preset(0.1, 1.0), &hundred_square_meters()).unwrap();
    sources.commit(&commit).unwrap();
    assert_eq!(
        root.read("meadow.toml"),
        "[[place]]\nid = \"meadow\"\nregion = \"vale\"\nscenery = [\n    \
         { asset = \"houses/hut\", position = [21.0, 0.0, 0.0] },\n    \
         { asset = \"rocks/big\", position = [40.0, 0.0, 0.0] },\n]\n"
    );
    let far = Stroke {
        path: vec![Vec3::new(100.0, 0.0, 0.0)],
        radius: 5.0,
    };
    assert!(erase_commit(&place, &preset(0.1, 1.0), &far).is_none());
}

#[test]
fn a_stroke_into_a_place_without_scenery_writes_a_new_list_one_item_per_line() {
    const BARE: &str = "[[place]]\nid = \"meadow\"\nregion = \"vale\"\n";
    let place = entry("meadow.toml", BARE, "place", "meadow");
    let items = scatter(&place, &preset(0.1, 1.5), &hundred_square_meters(), 1, flat);
    let root = Root::new("bare");
    fs::write(root.0.join("meadow.toml"), BARE).unwrap();
    Sources::new(&root.0)
        .commit(&scatter_commit(&place, &items).unwrap())
        .unwrap();
    let text = root.read("meadow.toml");
    assert_eq!(scenery_count(&text), items.len());
    assert_eq!(
        text.matches("\n    { asset = \"rocks/").count(),
        items.len(),
        "{text}"
    );
}
