use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_content::{ContentError, LogicRegistry};
use mudwright_core::math::Vec3;
use mudwright_ecs::World;
use mudwright_physics::{CollisionAsset, Pose, Shape};

use crate::bounds::Aabb;
use crate::place::BoundsSource;
use crate::testkit::validate_with;

/// A unit cube's corners.
fn corners() -> Vec<Vec3> {
    (0..8)
        .map(|i| Vec3::new((i & 1) as f32, ((i >> 1) & 1) as f32, (i >> 2) as f32))
        .collect()
}

/// A collision asset holding only an authored triangle mesh, as a file with one `UTM_` node
/// cooks to.
fn triangle_mesh() -> CollisionAsset {
    CollisionAsset {
        parts: vec![(
            Pose::IDENTITY,
            Shape::TriMesh {
                vertices: corners(),
                triangles: vec![[0, 1, 2], [1, 3, 2]],
            },
        )],
        hull: None,
        surface: None,
    }
}

/// A collision asset of an authored convex hull, as a file with one `UCX_` node cooks to.
fn hull() -> CollisionAsset {
    CollisionAsset {
        parts: vec![(Pose::IDENTITY, Shape::ConvexHull { points: corners() })],
        hull: None,
        surface: None,
    }
}

/// Generated collision: the render mesh's triangles and its hull.
fn generated() -> CollisionAsset {
    CollisionAsset {
        hull: Some(Shape::ConvexHull { points: corners() }),
        ..triangle_mesh()
    }
}

/// What the cooker knows of the test files' collision.
struct Files(BTreeMap<&'static str, Arc<CollisionAsset>>);

impl Files {
    fn new() -> Self {
        Files(BTreeMap::from([
            ("models/cave", Arc::new(triangle_mesh())),
            ("models/basin", Arc::new(triangle_mesh())),
            ("models/crate", Arc::new(triangle_mesh())),
            ("models/golem", Arc::new(triangle_mesh())),
            ("models/hull", Arc::new(hull())),
            ("models/rock", Arc::new(generated())),
        ]))
    }
}

impl BoundsSource for Files {
    fn asset(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn has_collision(&self, path: &str) -> bool {
        self.0.contains_key(path)
    }
    fn collision(&self, path: &str) -> Option<Arc<CollisionAsset>> {
        let file = path.split_once('#').map_or(path, |(file, _)| file);
        self.0.get(file).cloned()
    }
}

fn world() -> World {
    let mut w = World::new();
    crate::stream::register_components(&mut w);
    w.end_startup();
    w
}

/// The errors of `content` validated with the test files' collision.
fn errors(content: &str) -> Vec<ContentError> {
    let (v, _) = validate_with(
        &world(),
        content,
        &LogicRegistry::new(),
        Arc::new(Files::new()),
    );
    v.errors
}

/// A place in the vale holding one entity with these components.
fn place(id: &str, entity: &str, components: &str) -> String {
    format!(
        "[[place]]\nid = \"{id}\"\nregion = \"vale\"\nentities = [{{ id = \"{entity}\", position = [0, 0, 0], components = {{ {components} }} }}]\n\n"
    )
}

fn names(e: &ContentError, entry: &str, asset: &str) -> bool {
    let text = e.to_string();
    text.contains(&format!("entry `{entry}`")) && text.contains(&format!("`{asset}`"))
}

// req: ENG-PHYS-065
#[test]
fn a_trigger_and_a_water_body_shaped_by_a_triangle_mesh_are_each_reported_naming_entry_and_asset() {
    let content = [
        place(
            "cave",
            "mouth",
            "trigger = { shape = \"asset\", asset = \"models/cave\" }",
        ),
        place(
            "pond",
            "lake",
            "water = { shape = \"asset\", asset = \"models/basin#mesh\", surface = 1.5 }",
        ),
    ]
    .concat();
    let errors = errors(&content);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors.iter().any(|e| names(e, "cave", "models/cave")
            && e.message.contains("cave#mouth")
            && e.message.contains("trigger")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| names(e, "pond", "models/basin")
            && e.message.contains("pond#lake")
            && e.message.contains("water body")),
        "{errors:?}"
    );
}

#[test]
fn volumes_of_hulls_primitives_and_generated_collision_are_valid() {
    let content = [
        place(
            "cave",
            "mouth",
            "trigger = { shape = \"asset\", asset = \"models/hull\" }",
        ),
        place(
            "pond",
            "lake",
            "water = { shape = \"asset\", asset = \"models/rock\", surface = 1.5 }",
        ),
        place(
            "bay",
            "sea",
            "water = { shape = \"box\", size = [4, 2, 4], surface = 1 }",
        ),
        // An asset the cooker knows nothing of isn't reported here.
        place(
            "cove",
            "mouth",
            "trigger = { shape = \"asset\", asset = \"models/unknown\" }",
        ),
    ]
    .concat();
    let errors = errors(&content);
    assert!(errors.is_empty(), "{errors:?}");
}

// req: ENG-PHYS-041
#[test]
fn an_item_whose_file_has_a_triangle_mesh_is_reported_naming_the_file_and_the_item() {
    let content = r#"[[item]]
id = "crate"
name = "Crate"
mesh = "models/crate"

[[item]]
id = "boulder"
name = "Boulder"
mesh = "models/rock"
"#;
    let errors = errors(content);
    assert_eq!(errors.len(), 1, "{errors:?}");
    let e = &errors[0];
    assert!(names(e, "crate", "models/crate"), "{e}");
    assert!(e.message.contains("the item `crate`"), "{e}");
}

// req: ENG-PHYS-041
#[test]
fn an_entity_made_loose_by_a_dynamic_body_is_reported_by_its_definition_or_placement() {
    // A character's body as a loose object, by definition and by placement; and one with
    // no dynamic body, which is no loose object.
    let content = r#"[[character]]
id = "golem"
name = "Golem"
body = "models/golem"
components = { dynamic_body = {} }

[[character]]
id = "statue"
name = "Statue"
body = "models/golem"

[[place]]
id = "hall"
region = "vale"
entities = [
  { id = "plinth", position = [0, 0, 0], defines = "statue", components = { dynamic_body = {} } },
]
"#;
    let errors = errors(content);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors
            .iter()
            .any(|e| names(e, "golem", "models/golem") && e.message.contains("`golem`")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| names(e, "hall", "models/golem") && e.message.contains("hall#plinth")),
        "{errors:?}"
    );
}
