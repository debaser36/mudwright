use std::time::Duration;

use mudwright_assets::{CookedAsset, KindId, step2};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_physics::{
    COLLISION_SUB_ASSET, LayerMask, Layers, MovementIntent, PhysicsWorld, Pose, QueryFilter, Shape,
};

use super::*;
use crate::access::lend;
use crate::bounds::Aabb;
use crate::npc::{FullySimulated, Npc};
use crate::physics::{Physics, insert_scenery, register_physics, sweep_scenery};
use crate::place::BoundsSource;
use crate::stream::{AreaStage, Persistent};
use crate::testkit::*;

pub(crate) const TICK: f32 = 1.0 / 60.0;
pub(crate) const ROCKS: usize = 3000;
/// Play's step-2 slice.
pub(crate) const PLAY: Slice = Slice::Budget(Duration::from_millis(1));

/// What the cooker knows: rocks are 1 m boxes, slabs 40 × 0.2 × 40 m floors whose top is at
/// their position, walls 1 × 3 × 22 m along Z standing on their position, and all come from
/// glTF files, which have collision.
pub(crate) struct Cooked;

impl BoundsSource for Cooked {
    fn asset(&self, path: &str) -> Option<Aabb> {
        match path {
            "models/rock" => Some(Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5))),
            "models/slab" => Some(Aabb::new(
                Vec3::new(-20.0, -0.2, -20.0),
                Vec3::new(20.0, 0.0, 20.0),
            )),
            "models/wall" => Some(Aabb::new(
                Vec3::new(-0.5, 0.0, -11.0),
                Vec3::new(0.5, 3.0, 11.0),
            )),
            _ => None,
        }
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn has_collision(&self, path: &str) -> bool {
        path.starts_with("models/")
    }
}

pub(crate) fn collision_ref(path: &str) -> AssetRef {
    AssetRef::parse(&format!("{path}#{COLLISION_SUB_ASSET}")).unwrap()
}

/// A model file and its collision sub-asset, whose cooked bytes are `bytes`.
pub(crate) fn model(path: &str, bytes: Vec<u8>) -> [CookedAsset; 2] {
    let sub = collision_ref(path);
    [
        CookedAsset {
            sub_assets: vec![sub.id()],
            ..cooked(path, "texture")
        },
        CookedAsset {
            id: sub.id(),
            name: sub.to_string(),
            kind: KindId::of("collision"),
            parts: vec![bytes],
            dependencies: Vec::new(),
            sub_assets: Vec::new(),
            file_level: false,
        },
    ]
}

pub(crate) fn shape(pose: Pose, shape: Shape) -> Vec<u8> {
    CollisionAsset {
        parts: vec![(pose, shape)],
        hull: None,
        surface: None,
    }
    .encode()
}

/// The rock and the slab, with their collision.
pub(crate) fn models() -> Vec<CookedAsset> {
    let rock = shape(
        Pose::IDENTITY,
        Shape::Box {
            half_extents: Vec3::splat(0.5),
        },
    );
    let slab = shape(
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        Shape::Box {
            half_extents: Vec3::new(20.0, 0.1, 20.0),
        },
    );
    [model("models/rock", rock), model("models/slab", slab)]
        .into_iter()
        .flatten()
        .collect()
}

/// A place whose scenery is `rocks` rocks in rows of 60, 2 m apart, starting at `corner`,
/// then the slabs at `slabs`.
pub(crate) fn place_of(
    id: &str,
    extra: &str,
    corner: Vec3,
    rocks: usize,
    slabs: &[Vec3],
) -> String {
    let at = |p: Vec3, asset: &str| {
        format!(
            "{{ position = [{}, {}, {}], asset = \"models/{asset}\" }}",
            p.x, p.y, p.z
        )
    };
    let mut scenery: Vec<String> = (0..rocks)
        .map(|i| {
            let p = corner + Vec3::new((i % 60) as f32 * 2.0, 0.0, (i / 60) as f32 * 2.0);
            at(p, "rock")
        })
        .collect();
    scenery.extend(slabs.iter().map(|&p| at(p, "slab")));
    format!(
        "[[place]]\nid = \"{id}\"\nregion = \"vale\"\n{extra}scenery = [{}]\nentities = []\n\n",
        scenery.join(", ")
    )
}

/// Applies asset and job results until nothing is pending, without stepping streaming.
pub(crate) fn pump(f: &mut Fixture) {
    for _ in 0..10_000 {
        step2(&mut f.pool, &mut f.assets);
        if f.pool.pending() == 0 {
            step2(&mut f.pool, &mut f.assets);
            if f.pool.pending() == 0 {
                return;
            }
        }
        f.pool.wait_for_results(1);
    }
}

fn bodies(world: &World) -> usize {
    world.resource::<Physics>().world.body_count()
}

/// Physics over the content, with its steps scheduled.
pub(crate) fn physical(content: &str, extra: Vec<CookedAsset>) -> (Fixture, Schedule) {
    let mut b = ScheduleBuilder::new();
    let mut f = Fixture::physical(
        content,
        |w| register_physics(w, &mut b, PhysicsWorld::new(Layers::new(), TICK)),
        extra,
        &Cooked,
    );
    let schedule = b.build(&mut f.world);
    (f, schedule)
}

pub(crate) fn tick(f: &mut Fixture, schedule: &mut Schedule) {
    lend(&mut f.world, &mut f.streaming, |w| {
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            schedule.run_phase(w, phase);
        }
    });
}

fn npc(f: &mut Fixture, id: u64, at: Vec3, velocity: Vec3) -> Entity {
    let w = &mut f.world;
    let e = w.spawn();
    w.insert(e, Persistent(id));
    w.insert(e, Transform::from_translation(at));
    w.insert(e, Npc);
    w.insert(e, FullySimulated);
    w.insert(
        e,
        MovementIntent {
            velocity,
            ..MovementIntent::default()
        },
    );
    e
}

pub(crate) fn position(f: &Fixture, e: Entity) -> Vec3 {
    f.world.get::<Transform>(e).unwrap().translation
}

// req: ENG-PHYS-085, ENG-PHYS-035, ENG-WORLD-015
#[test]
fn an_area_of_3000_scenery_colliders_is_in_within_60_frames_and_loaded_only_then() {
    let content = place_of("quarry", "", Vec3::ZERO, ROCKS, &[]);
    let (mut f, _) = physical(&content, models());
    f.update(0.0);
    pump(&mut f);
    // Frame 1 is the step in which the load group is ready.
    let mut counts = Vec::new();
    for _ in 0..100 {
        f.streaming.step(&mut f.world, &f.assets, PLAY);
        counts.push(bodies(&f.world));
        if f.stage("quarry") == Some(AreaStage::Loaded) {
            break;
        }
        assert_eq!(f.stage("quarry"), Some(AreaStage::Spawning));
        assert!(*counts.last().unwrap() < ROCKS, "loaded once all are in");
    }
    assert!(counts.len() <= 60, "loaded after {} frames", counts.len());
    assert_eq!(counts.last(), Some(&ROCKS));
    assert!(counts.len() > 1, "inserted over several frames");
    let mut before = 0;
    for &n in &counts {
        assert!(n - before >= MIN_COLLIDERS_PER_FRAME.min(ROCKS - before));
        before = n;
    }
    // Collidable, each hit naming its area, item, and collision asset, and no entity.
    let rock = collision_ref("models/rock").id();
    for item in [0, 61, 2999] {
        let above = Vec3::new((item % 60) as f32 * 2.0, 5.0, (item / 60) as f32 * 2.0);
        let hit = f.world.resource::<Physics>().world.cast_ray(
            above,
            Vec3::NEG_Y,
            10.0,
            QueryFilter::layers(LayerMask::ALL),
        );
        let hit = hit.unwrap();
        assert!((hit.point.y - 0.5).abs() < 1.0e-3);
        assert_eq!(
            hit.owner,
            Owner::Scenery {
                area: Arc::from("quarry"),
                item: item as u32,
                asset: rock,
            }
        );
    }
    assert_eq!(f.world.entity_count(), 0, "scenery creates no entity");
    // Far away, the area unloads, and its colliders go in slices too.
    f.update(5000.0);
    let mut left = Vec::new();
    for _ in 0..100 {
        f.streaming.step(&mut f.world, &f.assets, PLAY);
        left.push(bodies(&f.world));
        if left.last() == Some(&0) {
            break;
        }
    }
    assert_eq!(f.stage("quarry"), None);
    assert!(left.len() > 1 && left.len() <= 60, "{left:?}");
    let mut before = ROCKS;
    for &n in &left {
        assert!(before - n >= MIN_COLLIDERS_PER_FRAME.min(before));
        before = n;
    }
    // Where spawning has no limit, as in Loading and Hold, one step inserts them all.
    f.update(0.0);
    pump(&mut f);
    f.streaming.step(&mut f.world, &f.assets, Slice::Unlimited);
    assert_eq!(f.stage("quarry"), Some(AreaStage::Loaded));
    assert_eq!(bodies(&f.world), ROCKS);
}

// As on the way to the main menu and back: the world is replaced with areas loaded.
#[test]
fn an_area_loaded_again_in_a_replaced_world_inserts_its_scenery_afresh() {
    let content = place_of("quarry", "", Vec3::ZERO, 10, &[]);
    let (mut f, _) = physical(&content, models());
    f.update(0.0);
    f.settle();
    assert_eq!(f.stage("quarry"), Some(AreaStage::Loaded));
    assert_eq!(bodies(&f.world), 10);
    let (_, items) = f.streaming.present_scenery().next().unwrap();
    // Loading the area again reads its scenery anew.
    let items: Arc<[SceneryItem]> = items.to_vec().into();
    f.world.replace();
    let mut slice = ColliderSlice::new(Slice::Unlimited);
    assert!(insert_scenery(
        &mut f.world,
        &f.assets,
        "quarry",
        &items,
        &mut slice
    ));
    sweep_scenery(&mut f.world, &BTreeSet::from(["quarry"]), slice);
    assert_eq!(bodies(&f.world), 10, "the old world's colliders are gone");
}

// req: ENG-PHYS-095
#[test]
fn an_npc_is_held_while_an_area_containing_it_isnt_loaded() {
    // Rocks to the north, then the floor under the NPC as the last scenery item.
    let quarry = place_of(
        "quarry",
        "",
        Vec3::new(-60.0, 0.0, 30.0),
        ROCKS - 1,
        &[Vec3::ZERO],
    );
    let (mut f, mut schedule) = physical(&quarry, models());
    f.update(0.0);
    pump(&mut f);
    let start = Vec3::new(1.0, 0.0, 2.0);
    let mut walker = None;
    let mut frames = 0;
    while f.stage("quarry") != Some(AreaStage::Loaded) {
        f.streaming.step(&mut f.world, &f.assets, PLAY);
        let e = *walker.get_or_insert_with(|| npc(&mut f, 0x10, start, Vec3::X * 2.0));
        tick(&mut f, &mut schedule);
        frames += 1;
        assert!(frames < 100);
        if f.stage("quarry") != Some(AreaStage::Loaded) {
            let at = position(&f, e);
            assert!(at.distance(start) < 0.01, "frame {frames}: {at}");
        }
    }
    assert!(frames > 1, "the floor arrived after the NPC spawned");
    let e = walker.unwrap();
    for _ in 0..60 {
        tick(&mut f, &mut schedule);
    }
    let at = position(&f, e);
    assert!(at.x > start.x + 1.5, "it walks once loaded: {at}");
    assert!(at.y.abs() < 0.05, "on the floor: {at}");

    // An NPC standing on another area's floor when that area starts unloading.
    let content = [
        place_of("home", "load_distance = 2000\n", Vec3::ZERO, 1, &[]),
        place_of(
            "bridge",
            "load_distance = 40\n",
            Vec3::new(100.0, 0.0, 30.0),
            1,
            &[Vec3::new(100.0, 0.0, 0.0)],
        ),
    ]
    .concat();
    let (mut f, mut schedule) = physical(&content, models());
    f.update(100.0);
    f.settle();
    assert_eq!(f.stage("bridge"), Some(AreaStage::Loaded));
    let start = Vec3::new(103.0, 0.0, 2.0);
    let e = npc(&mut f, 0x20, start, Vec3::ZERO);
    for _ in 0..10 {
        tick(&mut f, &mut schedule);
    }
    let rested = position(&f, e);
    assert!(rested.distance(start) < 0.01, "{rested}");
    f.update(-1000.0);
    for _ in 0..120 {
        f.streaming.step(&mut f.world, &f.assets, PLAY);
        tick(&mut f, &mut schedule);
        let at = position(&f, e);
        assert!(at.distance(rested) < 0.01, "it doesn't fall: {at}");
    }
    assert_eq!(f.stage("bridge"), None, "the bridge has unloaded");
    assert_eq!(f.stage("home"), Some(AreaStage::Loaded));
    // Back: the bridge loads again and releases it where it stood.
    f.update(100.0);
    pump(&mut f);
    for _ in 0..120 {
        f.streaming.step(&mut f.world, &f.assets, PLAY);
        tick(&mut f, &mut schedule);
    }
    assert_eq!(f.stage("bridge"), Some(AreaStage::Loaded));
    let at = position(&f, e);
    assert!(at.distance(rested) < 0.01, "{at}");
    let physics = f.world.resource::<Physics>();
    let body = physics.capsule(e).unwrap();
    assert_eq!(physics.world.is_held(body), Some(false));
}

// req: ENG-PHYS-005
#[test]
fn a_corrupted_collision_asset_of_a_required_area_is_a_load_failure_naming_it() {
    let content = place_of("ruin", "", Vec3::ZERO, 1, &[]);
    let mut extra = models();
    let rock = collision_ref("models/rock").id();
    for a in &mut extra {
        if a.id == rock {
            a.parts[0].truncate(5);
        }
    }
    let (mut f, _) = physical(&content, extra);
    f.update(0.0);
    f.settle();
    assert_eq!(f.stage("ruin"), Some(AreaStage::Failed));
    let failures = f.streaming.take_load_failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("models/rock#collision"),
        "names the file: {}",
        failures[0]
    );
    assert_eq!(bodies(&f.world), 0);
}
