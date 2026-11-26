use mudwright_content::LogicRegistry;
use mudwright_ecs::World;

use super::*;
use crate::testkit::validate_content;

fn world() -> World {
    let mut w = World::new();
    crate::stream::register_components(&mut w);
    w.end_startup();
    w
}

fn pond(water: &str) -> String {
    format!(
        "[[place]]\nid = \"pond\"\nregion = \"vale\"\nentities = [{{ id = \"lake\", position = [0, 0, 0], components = {{ water = {{ {water} }} }} }}]\n"
    )
}

#[test]
fn a_water_component_without_a_valid_shape_or_surface_is_invalid_content() {
    let world = world();
    let logic = LogicRegistry::new();
    for (water, bad) in [
        ("shape = \"cone\", surface = 1", "shape"),
        ("shape = \"box\", size = [4, 0, 4], surface = 1", "size"),
        ("shape = \"asset\", surface = 1", "asset"),
        ("shape = \"box\", size = [4, 2, 4]", "surface"),
    ] {
        let (v, _) = validate_content(&world, &pond(water), &logic);
        assert_eq!(v.errors.len(), 1, "{water}: {:?}", v.errors);
        let message = &v.errors[0].message;
        assert!(message.contains(&format!("`{bad}`")), "{water}: {message}");
        assert!(message.contains("`lake`"), "{water}: {message}");
    }
    for water in [
        "shape = \"box\", size = [4, 2, 4], surface = 1",
        "shape = \"asset\", asset = \"models/basin\", surface = -0.5",
    ] {
        let (v, _) = validate_content(&world, &pond(water), &logic);
        assert!(v.errors.is_empty(), "{water}: {:?}", v.errors);
    }
}

#[test]
fn a_water_body_is_its_box_or_the_volume_of_its_collision_asset() {
    let boxed = Water {
        shape: "box".into(),
        size: Vec3::new(4.0, 2.0, 6.0),
        surface: 1.0,
        ..Water::default()
    };
    assert_eq!(
        boxed.parts(None),
        Some(vec![(
            Pose::IDENTITY,
            Shape::Box {
                half_extents: Vec3::new(2.0, 1.0, 3.0)
            }
        )])
    );
    let cube: Vec<Vec3> = (0..8)
        .map(|i| Vec3::new((i & 1) as f32, ((i >> 1) & 1) as f32, (i >> 2) as f32))
        .collect();
    let hull = CollisionAsset {
        parts: vec![(
            Pose::IDENTITY,
            Shape::ConvexHull {
                points: cube.clone(),
            },
        )],
        hull: None,
    };
    let mesh = CollisionAsset {
        parts: vec![(
            Pose::IDENTITY,
            Shape::TriMesh {
                vertices: cube,
                triangles: vec![[0, 1, 2]],
            },
        )],
        hull: None,
    };
    let asset = Water {
        shape: "asset".into(),
        asset: "models/basin".into(),
        ..Water::default()
    };
    assert_eq!(asset.parts(Some(&hull)), Some(hull.parts.clone()));
    assert_eq!(asset.parts(Some(&mesh)), None);
    assert_eq!(asset.parts(None), None);
}
