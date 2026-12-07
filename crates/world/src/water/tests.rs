use mudwright_content::LogicRegistry;
use mudwright_ecs::{Schedule, World};
use mudwright_physics::{ARRIVAL_DISTANCE, MovementMode, NavAgent, NavState, TileCoord};

use super::*;
use crate::ids::placed_id;
use crate::npc::{FullySimulated, Npc};
use crate::physics::scenery_tests::{model, models, physical, pump, shape, tick};
use crate::physics::{NavTarget, Physics, load_body_collision};
use crate::testkit::{Fixture, validate_content};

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
        surface: None,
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
        surface: None,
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

/// A pond: a slab of ground whose top is at height 0, a lake of water 1.5 m deep in a
/// 6 × 1.5 × 6 m box at the origin, and a basin of the same size at x 10 whose shape is the
/// collision of `models/basin`.
fn ponds() -> String {
    let lake = "{ id = \"lake\", position = [0, 0.75, 0], components = { water = { shape = \"box\", size = [6, 1.5, 6], surface = 1.5 } } }";
    let basin = "{ id = \"basin\", position = [10, 0.75, 0], components = { water = { shape = \"asset\", asset = \"models/basin\", surface = 1.5 } } }";
    format!(
        "[[place]]\nid = \"pond\"\nregion = \"vale\"\nscenery = [{{ position = [0, 0, 0], asset = \"models/slab\" }}]\nentities = [{lake}, {basin}]\n\n"
    )
}

/// The pond, loaded, with the slab's collider in.
fn loaded_ponds() -> (Fixture, Schedule) {
    let basin = shape(
        Pose::IDENTITY,
        Shape::Box {
            half_extents: Vec3::new(3.0, 0.75, 3.0),
        },
    );
    let mut assets = models();
    assets.extend(model("models/basin", basin));
    let (mut f, schedule) = physical(&ponds(), assets);
    f.update(0.0);
    f.settle();
    (f, schedule)
}

/// Step 2's collision loads, twice with the assets they request loaded between, then a tick.
fn frame(f: &mut Fixture, schedule: &mut Schedule) {
    for _ in 0..2 {
        load_body_collision(&mut f.world, &f.streaming, &mut f.assets);
        pump(f);
    }
    tick(f, schedule);
}

fn live(f: &Fixture, name: &str) -> Entity {
    f.streaming.entities[&placed_id("pond", name)]
}

/// A fully simulated NPC standing at `at`, persistent ID `id`.
fn npc(f: &mut Fixture, id: u64, at: Vec3) -> Entity {
    let w = &mut f.world;
    let e = w.spawn();
    w.insert(e, Persistent(id));
    w.insert(e, Transform::from_translation(at + Vec3::Y * 0.01));
    w.insert(e, Npc);
    w.insert(e, FullySimulated);
    e
}

fn mode(f: &Fixture, e: Entity) -> MovementMode {
    let p = f.world.resource::<Physics>();
    p.world.character(p.capsule(e).unwrap()).unwrap().mode
}

// req: ENG-PHYS-012
#[test]
fn a_water_entity_holds_water_in_its_box_or_its_model_s_collision_up_to_its_surface() {
    let (mut f, mut schedule) = loaded_ponds();
    let (lake, basin) = (live(&f, "lake"), live(&f, "basin"));
    // The area's load group loads the basin's collision with the area.
    let group = &f.tables["vale"].areas["pond"].assets;
    assert!(
        group.iter().any(|a| a == "models/basin#collision"),
        "{group:?}"
    );
    tick(&mut f, &mut schedule);
    {
        let p = f.world.resource::<Physics>();
        assert!(p.water_body(lake).is_some());
        assert!(
            p.water_body(basin).is_none(),
            "before step 2 hands its collision over"
        );
    }
    frame(&mut f, &mut schedule);
    assert!(f.world.resource::<Physics>().water_body(basin).is_some());
    let in_lake = npc(&mut f, 0x10, Vec3::ZERO);
    let in_basin = npc(&mut f, 0x11, Vec3::new(10.0, 0.0, 0.0));
    let dry = npc(&mut f, 0x12, Vec3::new(-10.0, 0.0, 0.0));
    for _ in 0..10 {
        tick(&mut f, &mut schedule);
    }
    assert_eq!(mode(&f, in_lake), MovementMode::Swimming);
    assert_eq!(mode(&f, in_basin), MovementMode::Swimming);
    assert_eq!(mode(&f, dry), MovementMode::Grounded);
    // Lowering the lake's surface below the swim depth, as an effect would, returns the
    // swimmer to walking.
    f.world.get_mut::<Water>(lake).unwrap().surface = 0.5;
    for _ in 0..10 {
        tick(&mut f, &mut schedule);
    }
    let p = f.world.resource::<Physics>();
    assert_eq!(
        p.world.water_surface(p.water_body(lake).unwrap()),
        Some(0.5)
    );
    drop(p);
    assert_eq!(mode(&f, in_lake), MovementMode::Grounded);
    assert_eq!(mode(&f, in_basin), MovementMode::Swimming);
    // A water entity that despawns takes its water with it.
    f.world.despawn(basin);
    tick(&mut f, &mut schedule);
    assert!(f.world.resource::<Physics>().water_body(basin).is_none());
    for _ in 0..10 {
        tick(&mut f, &mut schedule);
    }
    assert_eq!(mode(&f, in_basin), MovementMode::Grounded);
}

// req: ENG-PHYS-028
#[test]
fn an_npc_in_a_water_entity_s_deep_water_swims_to_the_nearest_navmesh_point_then_walks_on() {
    let (mut f, mut schedule) = loaded_ponds();
    frame(&mut f, &mut schedule);
    {
        let mut p = f.world.resource_mut::<Physics>();
        for x in -1..=0 {
            for z in -1..=0 {
                let input = p.world.tile_input(TileCoord { x, z }, NavAgent::default());
                p.world.insert_tile(input.build().unwrap()).unwrap();
            }
        }
        // The lake's deep water is no navmesh.
        let reach = Vec3::new(10.0, 4.0, 10.0);
        let p = p.world.nearest_navmesh_point(Vec3::Y * 0.5, reach).unwrap();
        assert!(p.x.abs().max(p.z.abs()) > 2.9, "{p}");
    }
    // 1.5 m from the lake's eastern shore, with a target west of the lake.
    let start = Vec3::new(1.5, 0.0, 0.0);
    let shore = {
        let mut p = f.world.resource_mut::<Physics>();
        p.world
            .nearest_navmesh_point(start + Vec3::Y * 0.5, Vec3::new(10.0, 4.0, 10.0))
            .unwrap()
    };
    let target = Vec3::new(-10.0, 0.0, 0.0);
    let e = npc(&mut f, 0x10, start);
    f.world.insert(e, NavTarget(target));
    tick(&mut f, &mut schedule);
    assert_eq!(mode(&f, e), MovementMode::Swimming);
    let mut ticks = 1;
    while mode(&f, e) == MovementMode::Swimming {
        let p = f.world.get::<Transform>(e).unwrap().translation;
        assert!(p.x >= start.x - 1.0e-3, "tick {ticks}: swam west to {p}");
        tick(&mut f, &mut schedule);
        ticks += 1;
        assert!(ticks < 600, "still swimming");
    }
    let out = f.world.get::<Transform>(e).unwrap().translation;
    let flat = |a: Vec3, b: Vec3| (a.x - b.x).hypot(a.z - b.z);
    assert!(
        flat(out, shore) <= 0.5,
        "left the water at {out}, not at {shore}"
    );
    for _ in 0..60 * 60 {
        if f.world.resource::<Physics>().nav_state(e) == Some(NavState::Arrived) {
            break;
        }
        tick(&mut f, &mut schedule);
        assert_ne!(mode(&f, e), MovementMode::Swimming, "back in the lake");
    }
    let at = f.world.get::<Transform>(e).unwrap().translation;
    assert!(flat(at, target) <= ARRIVAL_DISTANCE, "stopped at {at}");
}
