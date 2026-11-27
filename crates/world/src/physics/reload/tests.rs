use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetId, Assets, step2};
use mudwright_content::LogicRegistry;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Schedule, Transform};
use mudwright_physics::{
    BodyDesc, BodyKind, Layer, LayerMask, Owner, Pose, QueryFilter, QueryShape, Shape,
};

use crate::ids::placed_id;
use crate::physics::scenery_tests::{Cooked, model, models, physical, shape, tick};
use crate::physics::{Physics, Player, load_body_collision};
use crate::stream::{AreaStage, Persistent, Slice};
use crate::testkit::*;

/// The gap a resting capsule keeps above the ground.
const SKIN: f32 = 0.01;
/// How far apart the placed rocks stand along X.
const SPACING: f32 = 5.0;

/// One frame: step 2 without a limit, with physics' collision work after spawning, then one
/// tick.
fn frame(f: &mut Fixture, schedule: &mut Schedule) {
    step2(&mut f.pool, &mut f.assets);
    f.streaming.step(&mut f.world, &f.assets, Slice::Unlimited);
    load_body_collision(&mut f.world, &f.streaming, &mut f.assets);
    tick(f, schedule);
}

/// Frames until `done` holds.
fn until(f: &mut Fixture, schedule: &mut Schedule, done: impl Fn(&Fixture) -> bool) {
    for _ in 0..10_000 {
        frame(f, schedule);
        if done(f) {
            return;
        }
        if f.pool.pending() > 0 {
            f.pool.wait_for_results(1);
        }
    }
    panic!("never happened");
}

/// The height at which a ray straight down at `x`, `z` first meets the world or a loose
/// object.
fn top(f: &Fixture, x: f32, z: f32) -> Option<f32> {
    let mask = LayerMask::of(&[Layer::WORLD, Layer::LOOSE_OBJECT]);
    f.world
        .resource::<Physics>()
        .world
        .cast_ray(
            Vec3::new(x, 5.0, z),
            Vec3::NEG_Y,
            10.0,
            QueryFilter::layers(mask),
        )
        .map(|hit| hit.point.y)
}

fn near(height: Option<f32>, expected: f32) -> bool {
    height.is_some_and(|h| (h - expected).abs() < 0.05)
}

/// A rock's glTF file and buffer: a drawn triangle, and a `UBX_` collision node over a unit
/// box standing on the origin, scaled by `width` along X and Z, so the rock's collision is a
/// box `width` m wide and 1 m high.
fn rock_gltf(width: &str) -> (String, Vec<u8>) {
    let drawn = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let unit = [-0.5f32, 0.0, -0.5, 0.5, 1.0, 0.5, 0.5, 0.0, -0.5];
    let mut bin: Vec<u8> = drawn
        .iter()
        .chain(&unit)
        .flat_map(|x| x.to_le_bytes())
        .collect();
    bin.extend([0u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()));
    let gltf = format!(
        r#"{{
        "asset": {{"version": "2.0"}}, "scene": 0, "scenes": [{{"nodes": [0, 1]}}],
        "nodes": [{{"mesh": 0, "name": "rock"}},
            {{"mesh": 1, "name": "UBX_rock", "scale": [{width}, 1, {width}]}}],
        "meshes": [
            {{"name": "rock", "primitives": [{{"attributes": {{"POSITION": 0}}, "indices": 2}}]}},
            {{"name": "hull", "primitives": [{{"attributes": {{"POSITION": 1}}, "indices": 2}}]}}],
        "accessors": [
            {{"bufferView": 0, "componentType": 5126, "type": "VEC3", "count": 3}},
            {{"bufferView": 1, "componentType": 5126, "type": "VEC3", "count": 3}},
            {{"bufferView": 2, "componentType": 5125, "type": "SCALAR", "count": 3}}],
        "bufferViews": [
            {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
            {{"buffer": 0, "byteOffset": 36, "byteLength": 36}},
            {{"buffer": 0, "byteOffset": 72, "byteLength": 12}}],
        "buffers": [{{"uri": "rock.bin", "byteLength": 84}}]
    }}"#
    );
    (gltf, bin)
}

/// Where the trigger and the water body shaped by the rock's collision stand along X.
const VOLUMES: [(&str, f32); 2] = [("t", 105.0), ("w", 110.0)];

/// The quarry: 14 rocks of scenery, then 3 static rock entities and 3 loose ones, all
/// `SPACING` apart along X from the origin; beyond them, a trigger and a water body whose
/// shape is the rock's collision.
fn quarry() -> String {
    let at = |i: usize| i as f32 * SPACING;
    let scenery: Vec<String> = (0..14)
        .map(|i| {
            format!(
                "{{ position = [{}, 0, 0], asset = \"models/rock\" }}",
                at(i)
            )
        })
        .collect();
    let mut entities: Vec<String> = (14..20)
        .map(|i| {
            let body = if i < 17 {
                ", components = { static_body = {} }"
            } else {
                ""
            };
            format!(
                "{{ id = \"r{i}\", position = [{}, 0, 0], defines = \"rock\"{body} }}",
                at(i)
            )
        })
        .collect();
    let [(t, tx), (w, wx)] = VOLUMES;
    entities.push(format!("{{ id = \"{t}\", position = [{tx}, 0, 0], components = {{ trigger = {{ shape = \"asset\", asset = \"models/rock\" }} }} }}"));
    entities.push(format!("{{ id = \"{w}\", position = [{wx}, 0, 0], components = {{ water = {{ shape = \"asset\", asset = \"models/rock\", surface = 0.5 }} }} }}"));
    format!(
        "[[item]]\nid = \"rock\"\nname = \"Rock\"\nmesh = \"models/rock\"\n\n[[place]]\nid = \"quarry\"\nregion = \"vale\"\nscenery = [{}]\nentities = [{}]\n",
        scenery.join(", "),
        entities.join(", ")
    )
}

/// The ground under the quarry, whose top is at height 0.
fn ground(f: &mut Fixture) {
    let owner = Owner::Scenery {
        area: Arc::from("ground"),
        item: 0,
        asset: AssetId::of("ground"),
    };
    let floor = BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(50.0, -0.1, 0.0)),
        Shape::Box {
            half_extents: Vec3::new(60.0, 0.1, 20.0),
        },
        Layer::WORLD,
        owner,
    );
    f.world
        .resource_mut::<Physics>()
        .world
        .add_body(floor)
        .unwrap();
}

/// Where each of the 20 rocks stands: the scenery's, then each entity's.
fn rocks(f: &Fixture) -> Vec<Vec3> {
    let mut out: Vec<Vec3> = (0..14)
        .map(|i| Vec3::new(i as f32 * SPACING, 0.0, 0.0))
        .collect();
    for i in 14..20 {
        let id = placed_id("quarry", &format!("r{i}"));
        let e = f.streaming.entities[&id];
        out.push(f.world.get::<Transform>(e).unwrap().translation);
    }
    out
}

/// Whether the trigger's and the water body's shapes reach `dx` along X from their middle,
/// halfway up.
fn volumes_reach(f: &Fixture, dx: f32) -> bool {
    let physics = f.world.resource::<Physics>();
    let mask = LayerMask::of(&[Layer::TRIGGER, Layer::WATER]);
    VOLUMES.iter().all(|&(name, x)| {
        let e = f.streaming.entities[&placed_id("quarry", name)];
        let probe = QueryShape::Sphere { radius: 0.05 };
        let pose = Pose::at(Vec3::new(x + dx, 0.5, 0.0));
        physics
            .world
            .overlap(probe, pose, QueryFilter::layers(mask))
            .iter()
            .any(|(_, owner)| *owner == Owner::Entity(e.to_bits()))
    })
}

fn place_player(f: &mut Fixture, at: Vec3) -> Entity {
    let e = f.world.spawn();
    f.world.insert(e, Persistent(1));
    f.world.insert(e, Transform::from_translation(at));
    f.world.insert(e, Player);
    e
}

// req: ENG-PHYS-036
#[test]
fn an_edited_collision_mesh_changes_all_20_rocks_within_2_s_and_pushes_a_character_out() {
    let src = Dir::new();
    std::fs::create_dir_all(src.0.join("models")).unwrap();
    let (gltf, bin) = rock_gltf("1");
    std::fs::write(src.0.join("models/rock.gltf"), gltf).unwrap();
    std::fs::write(src.0.join("models/rock.bin"), bin).unwrap();
    let (mut f, mut schedule) = physical(&quarry(), Vec::new());
    // A development build: the rock is cooked from its source, which hot reload watches.
    let mut kinds = physics_kinds();
    kinds.register(mudwright_render::mesh_kind());
    let cache = f.dir.0.join("cache");
    f.assets = Assets::with_sources(Arc::new(kinds), f.stack.clone(), &src.0, &cache, 4);
    ground(&mut f);
    f.update(0.0);
    // Each rock is 1 m wide: its middle is 1 m high, and 0.9 m to its side is the ground.
    until(&mut f, &mut schedule, |f| {
        f.stage("quarry") == Some(AreaStage::Loaded)
            && rocks(f).iter().all(|p| near(top(f, p.x, p.z), 1.0))
            && volumes_reach(f, 0.0)
    });
    for p in rocks(&f) {
        assert!(near(top(&f, p.x - 0.9, p.z), 0.0), "{p}");
    }
    assert!(!volumes_reach(&f, -0.9));
    // A character stands 1 m from the first rock's middle, clear of it.
    let player = place_player(&mut f, Vec3::new(1.0, SKIN, 0.0));
    for _ in 0..10 {
        frame(&mut f, &mut schedule);
    }
    let x = |f: &Fixture| f.world.get::<Transform>(player).unwrap().translation;
    assert!((x(&f).x - 1.0).abs() < 1.0e-3, "{}", x(&f));

    // The rock's collision becomes 2.4 m wide: every rock, the trigger, and the water body
    // reach 0.9 m to their side.
    let (gltf, _) = rock_gltf("2.4");
    std::fs::write(src.0.join("models/rock.gltf"), gltf).unwrap();
    let saved = Instant::now();
    f.assets.check_sources();
    until(&mut f, &mut schedule, |f| {
        rocks(f).iter().all(|p| near(top(f, p.x - 0.9, p.z), 1.0)) && volumes_reach(f, -0.9)
    });
    within_budget(
        "all 20 rocks changed",
        saved.elapsed(),
        Duration::from_secs(2),
    );
    // The character inside the new shape is pushed out to its side, and stays on the ground.
    for _ in 0..60 {
        frame(&mut f, &mut schedule);
    }
    let end = x(&f);
    assert!(end.x >= 1.2 + 0.3 - 1.0e-3, "still inside at {end}");
    assert!(end.y.abs() < 0.05, "{end}");
}

/// A place `quarry` whose scenery is the models at these positions along X.
fn quarry_of(items: &[(f32, &str)]) -> String {
    let scenery: Vec<String> = items
        .iter()
        .map(|(x, m)| format!("{{ position = [{x}, 0, 0], asset = \"models/{m}\" }}"))
        .collect();
    format!(
        "[[place]]\nid = \"quarry\"\nregion = \"vale\"\nscenery = [{}]\nentities = []\n",
        scenery.join(", ")
    )
}

/// Applies the edited place entry `quarry` of `content`, with its area table as the cooker
/// builds it.
fn reload(f: &mut Fixture, content: &str) {
    let logic = LogicRegistry::new();
    let entry = checked(&f.world, content, &logic)
        .into_iter()
        .find(|c| c.entry.kind == "place" && c.entry.id == "quarry")
        .unwrap();
    let (_, table) = rebuilt_from(&f.world, content, &logic, &Cooked);
    let info = table.areas["quarry"].clone();
    let warnings = f.streaming.reload_place(&mut f.world, &entry, info);
    assert!(warnings.is_empty(), "{warnings:?}");
}

// req: ENG-WORLD-032
#[test]
fn a_rock_added_to_a_loaded_place_is_collidable_within_2_s_without_a_restart() {
    // Rocks are 1 m boxes around their position; a boulder is a 2 m one.
    let mut list = models();
    let boulder = shape(
        Pose::IDENTITY,
        Shape::Box {
            half_extents: Vec3::ONE,
        },
    );
    list.extend(model("models/boulder", boulder));
    let mut items = vec![(0.0, "rock"), (2.0, "rock")];
    let (mut f, mut schedule) = physical(&quarry_of(&items), list);
    f.update(0.0);
    until(&mut f, &mut schedule, |f| {
        f.stage("quarry") == Some(AreaStage::Loaded)
    });
    assert!(near(top(&f, 2.0, 0.0), 0.5));
    assert_eq!(top(&f, 4.0, 0.0), None);

    // One more rock, whose collision is loaded.
    items.push((4.0, "rock"));
    let start = Instant::now();
    reload(&mut f, &quarry_of(&items));
    until(&mut f, &mut schedule, |f| near(top(f, 4.0, 0.0), 0.5));
    within_budget("a rock added", start.elapsed(), Duration::from_secs(2));

    // A boulder, whose collision isn't loaded: the previous colliders stay while it is read.
    items.push((8.0, "boulder"));
    f.assets.set_read_delay(Duration::from_millis(100));
    let start = Instant::now();
    reload(&mut f, &quarry_of(&items));
    frame(&mut f, &mut schedule);
    assert_eq!(top(&f, 8.0, 0.0), None);
    for x in [0.0, 2.0, 4.0] {
        assert!(near(top(&f, x, 0.0), 0.5), "the rock at {x} while it loads");
    }
    until(&mut f, &mut schedule, |f| near(top(f, 8.0, 0.0), 1.0));
    within_budget(
        "a boulder with a new collision asset added",
        start.elapsed(),
        Duration::from_secs(2),
    );
    f.assets.set_read_delay(Duration::ZERO);
    for x in [0.0, 2.0, 4.0] {
        assert!(near(top(&f, x, 0.0), 0.5), "the rock at {x}");
    }
    assert_eq!(f.world.resource::<Physics>().world.body_count(), 4);
}
