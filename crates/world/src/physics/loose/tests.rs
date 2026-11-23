use mudwright_assets::CookedAsset;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Schedule};

use super::*;
use crate::ids::placed_id;
use crate::physics::scenery::tests::{
    PLAY, ROCKS, model, models, physical, place_of, position, pump, shape, tick,
};
use crate::state::{capture, decode_body, encode_body, install, schema_of};
use crate::stream::{AreaStage, Slice};
use crate::testkit::Fixture;

/// The test item: a 20 cm box whose mesh's file has collision.
const COIN: &str = "[[item]]\nid = \"coin\"\nname = \"Coin\"\nmesh = \"models/coin\"\n\n";

/// The rock, the slab, and the coin, with their collision.
fn assets() -> Vec<CookedAsset> {
    let coin = shape(
        Pose::IDENTITY,
        Shape::Box {
            half_extents: Vec3::splat(0.1),
        },
    );
    let mut list = models();
    list.extend(model("models/coin", coin));
    list
}

/// A place as [`place_of`] makes it, holding coins at `coins`.
fn with_coins(place: String, coins: &[(String, Vec3)]) -> String {
    let list: Vec<String> = coins
        .iter()
        .map(|(id, p)| {
            format!(
                "{{ id = \"{id}\", position = [{}, {}, {}], defines = \"coin\" }}",
                p.x, p.y, p.z
            )
        })
        .collect();
    place.replace(
        "entities = []",
        &format!("entities = [{}]", list.join(", ")),
    )
}

/// One frame: step 2 within `slice`, with the coins' collision, then a tick.
fn frame(f: &mut Fixture, schedule: &mut Schedule, slice: Slice) {
    f.streaming.step(&mut f.world, &f.assets, slice);
    load_body_collision(&mut f.world, &f.streaming, &mut f.assets);
    pump(f);
    tick(f, schedule);
}

fn live(f: &Fixture, place: &str, name: &str) -> Option<Entity> {
    f.streaming.entities.get(&placed_id(place, name)).copied()
}

fn held(f: &Fixture, e: Entity) -> Option<bool> {
    let physics = f.world.resource::<Physics>();
    physics.world.is_held(physics.loose_body(e)?)
}

// req: ENG-PHYS-087
#[test]
fn a_save_with_100_items_on_the_floors_of_a_3000_collider_area_loads_them_all_in_place() {
    // Rocks to the north, then the floor under the coins as the last scenery item.
    let coins: Vec<(String, Vec3)> = (0..100)
        .map(|i| {
            let at = Vec3::new(-4.5 + (i % 10) as f32, 0.5, -4.5 + (i / 10) as f32);
            (format!("c{i}"), at)
        })
        .collect();
    let quarry = place_of(
        "quarry",
        "",
        Vec3::new(-60.0, 0.0, 30.0),
        ROCKS - 1,
        &[Vec3::ZERO],
    );
    let content = format!("{COIN}{}", with_coins(quarry, &coins));
    let (mut f, mut schedule) = physical(&content, assets());
    f.update(0.0);
    f.settle();
    for _ in 0..120 {
        frame(&mut f, &mut schedule, PLAY);
    }
    let saved: Vec<(String, Vec3)> = coins
        .iter()
        .map(|(name, _)| {
            let at = position(&f, live(&f, "quarry", name).unwrap());
            assert!((at.y - 0.1).abs() < 0.01, "{name} rests on the floor: {at}");
            (name.clone(), at)
        })
        .collect();
    let schema = schema_of(&f.world);
    let bytes = encode_body(&capture(&f.world, &f.streaming, "vale", 1), &schema).unwrap();
    for run in 0..10 {
        let (mut f, mut schedule) = physical(&content, assets());
        let state = decode_body(&bytes, &schema).unwrap();
        let table = f.tables["vale"].clone();
        let warnings = install(&state, &mut f.world, &mut f.streaming, &table);
        assert!(warnings.is_empty(), "{warnings:?}");
        f.update(0.0);
        pump(&mut f);
        // Colliders arrive over several frames, the floor last, while ticks run.
        let mut held_before_loaded = 0;
        let mut frames = 0;
        while f.stage("quarry") != Some(AreaStage::Loaded) {
            frame(&mut f, &mut schedule, PLAY);
            frames += 1;
            assert!(frames < 200, "run {run}");
            if f.stage("quarry") != Some(AreaStage::Loaded) {
                held_before_loaded += coins
                    .iter()
                    .filter_map(|(name, _)| live(&f, "quarry", name))
                    .filter(|&e| held(&f, e) == Some(true))
                    .count();
            }
        }
        assert!(
            held_before_loaded > 0,
            "run {run}: coins had bodies, held, before"
        );
        for _ in 0..60 {
            frame(&mut f, &mut schedule, PLAY);
        }
        for (name, at) in &saved {
            let e = live(&f, "quarry", name).unwrap_or_else(|| panic!("run {run}: {name} lost"));
            let now = position(&f, e);
            assert!(
                now.distance(*at) < 0.01,
                "run {run}: {name} at {now}, saved {at}"
            );
            assert_eq!(held(&f, e), Some(false));
        }
    }
}

// req: ENG-PHYS-088
#[test]
fn an_item_on_another_areas_floor_is_held_while_that_area_unloads_and_released_on_return() {
    // The coin belongs to home, which stays loaded, and lies on the bridge's floor.
    let home = with_coins(
        place_of("home", "load_distance = 2000\n", Vec3::ZERO, 1, &[]),
        &[("c".to_owned(), Vec3::new(103.0, 0.5, 2.0))],
    );
    let bridge = place_of(
        "bridge",
        "load_distance = 40\n",
        Vec3::new(100.0, 0.0, 30.0),
        1,
        &[Vec3::new(100.0, 0.0, 0.0)],
    );
    let content = format!("{COIN}{home}{bridge}");
    let (mut f, mut schedule) = physical(&content, assets());
    f.update(100.0);
    f.settle();
    assert_eq!(f.stage("bridge"), Some(AreaStage::Loaded));
    let coin = live(&f, "home", "c").unwrap();
    for _ in 0..60 {
        frame(&mut f, &mut schedule, PLAY);
    }
    let rested = position(&f, coin);
    assert!((rested.y - 0.1).abs() < 0.01, "{rested}");
    // Walking away unloads the bridge first.
    f.update(-1000.0);
    for _ in 0..120 {
        frame(&mut f, &mut schedule, PLAY);
        let at = position(&f, coin);
        assert!(at.distance(rested) < 0.01, "it doesn't fall: {at}");
    }
    assert_eq!(f.stage("bridge"), None, "the bridge has unloaded");
    assert_eq!(f.stage("home"), Some(AreaStage::Loaded));
    assert_eq!(held(&f, coin), Some(true));
    // Back: the bridge loads again and releases it where it lay.
    f.update(100.0);
    pump(&mut f);
    for _ in 0..120 {
        frame(&mut f, &mut schedule, PLAY);
    }
    assert_eq!(f.stage("bridge"), Some(AreaStage::Loaded));
    let at = position(&f, coin);
    assert!(at.distance(rested) < 0.01, "{at}");
    assert_eq!(held(&f, coin), Some(false));
}

/// What a ray straight down through `p` hits among loose objects.
fn loose_hit(f: &Fixture, p: Vec3) -> Option<Owner> {
    let filter = mudwright_physics::QueryFilter::layers(Layer::LOOSE_OBJECT.mask());
    let physics = f.world.resource::<Physics>();
    let hit = physics
        .world
        .cast_ray(p + Vec3::Y * 2.0, Vec3::NEG_Y, 4.0, filter);
    hit.map(|h| h.owner)
}

// req: ENG-ENT-024
#[test]
fn a_picked_up_item_no_longer_collides_and_a_dropped_one_does_near_its_carrier() {
    let floor = place_of("yard", "", Vec3::new(0.0, 0.0, 30.0), 1, &[Vec3::ZERO]);
    let content = format!(
        "{COIN}{}",
        with_coins(floor, &[("c".to_owned(), Vec3::new(1.0, 0.5, 1.0))])
    );
    let (mut f, mut schedule) = physical(&content, assets());
    f.update(0.0);
    f.settle();
    let carrier = Vec3::new(-2.0, 0.0, 0.0);
    let player = f
        .streaming
        .spawn_player(&mut f.world, 1, Transform::from_translation(carrier));
    f.world.insert(player, crate::items::Carrier {});
    for _ in 0..30 {
        frame(&mut f, &mut schedule, PLAY);
    }
    let coin = live(&f, "yard", "c").unwrap();
    let lay = position(&f, coin);
    let owner = Owner::Entity(coin.to_bits());
    assert_eq!(
        loose_hit(&f, lay),
        Some(owner.clone()),
        "it collides where it lies"
    );
    let id = placed_id("yard", "c");
    let mut next = 100;
    let mut ids = || {
        next += 1;
        next
    };
    let into = crate::inventory::Dest::Carrier(1);
    f.streaming
        .transfer(&mut f.world, &mut ids, id, into, 1)
        .unwrap();
    frame(&mut f, &mut schedule, PLAY);
    assert_eq!(f.world.resource::<Physics>().loose_body(coin), None);
    assert_eq!(loose_hit(&f, lay), None, "no longer collides");
    f.streaming
        .transfer(&mut f.world, &mut ids, id, crate::inventory::Dest::Drop, 1)
        .unwrap();
    for _ in 0..60 {
        frame(&mut f, &mut schedule, PLAY);
    }
    let at = position(&f, coin);
    assert_eq!(loose_hit(&f, at), Some(owner), "collides again");
    assert!((at.y - 0.1).abs() < 0.01, "it fell to the floor: {at}");
    let horizontal = Vec3::new(at.x - carrier.x, 0.0, at.z - carrier.z).length();
    assert!(horizontal <= 1.0, "{horizontal} m from its carrier");
}

#[test]
fn a_door_gets_the_parts_of_its_mesh_file_s_collision_and_a_kinematic_body() {
    let (mut f, mut schedule) = physical("", models());
    let e = f.world.spawn();
    f.world.insert(e, Persistent(0x40));
    f.world.insert(e, Transform::IDENTITY);
    f.world.insert(e, crate::door::Door::default());
    let rock = AssetRef::parse("models/rock").unwrap();
    f.world.insert(e, ModelAsset(rock));
    for _ in 0..100 {
        load_body_collision(&mut f.world, &f.streaming, &mut f.assets);
        pump(&mut f);
        if f.world.has::<BodyCollision>(e) {
            break;
        }
    }
    let parts = f.world.get::<BodyCollision>(e).unwrap().parts.clone();
    assert_eq!(parts.len(), 1);
    tick(&mut f, &mut schedule);
    let physics = f.world.resource::<Physics>();
    let body = physics.door_body(e).unwrap();
    assert_eq!(physics.world.pose(body), Some(Pose::IDENTITY));
}
