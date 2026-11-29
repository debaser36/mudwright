use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};

use super::SKIN;
use crate::{
    BodyDesc, BodyId, BodyKind, CharacterDesc, CharacterSettings, GRAVITY, Layer, Layers,
    MAX_PUSH_OUT_SPEED, MovementIntent, MovementMode, NavAgent, Owner, PhysicsWorld, Pose,
    STUCK_AFTER, Shape, TileCoord,
};

const TICK: f32 = 1.0 / 60.0;

fn world() -> PhysicsWorld {
    PhysicsWorld::new(Layers::new(), TICK)
}

fn scenery(item: u32) -> Owner {
    Owner::Scenery {
        area: Arc::from("test"),
        item,
        asset: AssetId::of("block.glb"),
    }
}

/// A static box of scenery from `min` to `max`, turned by `rotation` about its center.
fn block_turned(w: &mut PhysicsWorld, min: Vec3, max: Vec3, rotation: Quat) -> BodyId {
    let pose = Pose {
        position: (min + max) * 0.5,
        rotation,
    };
    let shape = Shape::Box {
        half_extents: (max - min) * 0.5,
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        pose,
        shape,
        Layer::WORLD,
        scenery(0),
    ))
    .unwrap()
}

fn block(w: &mut PhysicsWorld, min: Vec3, max: Vec3) -> BodyId {
    block_turned(w, min, max, Quat::IDENTITY)
}

/// A floor whose top is at height 0.
fn floor(w: &mut PhysicsWorld) {
    block(w, Vec3::new(-30.0, -0.2, -30.0), Vec3::new(30.0, 0.0, 30.0));
}

/// A flight of `steps` steps of `rise` rising along +x from x = 0, each `tread` deep, ending
/// in a landing 20 m deep. Returns the landing's height.
fn stairs(w: &mut PhysicsWorld, steps: usize, rise: f32, tread: f32) -> f32 {
    for k in 1..=steps {
        let x = (k - 1) as f32 * tread;
        let end = if k == steps { x + 20.0 } else { x + tread };
        block(
            w,
            Vec3::new(x, -0.1, -3.0),
            Vec3::new(end, k as f32 * rise, 3.0),
        );
    }
    steps as f32 * rise
}

/// A ramp of `degrees` rising along +x from x = 0 for `run` meters, then a landing 20 m deep.
/// Returns the landing's height.
fn ramp(w: &mut PhysicsWorld, degrees: f32, run: f32) -> f32 {
    let a = degrees.to_radians();
    let top = run * a.tan();
    let length = run / a.cos();
    // A slab 0.2 m thick whose top face runs from (0, 0) to (run, top).
    let normal = Vec3::new(-a.sin(), a.cos(), 0.0);
    let middle = Vec3::new(run * 0.5, top * 0.5, 0.0) - normal * 0.1;
    let half = Vec3::new(length * 0.5, 0.1, 3.0);
    block_turned(w, middle - half, middle + half, Quat::from_rotation_z(a));
    block(
        w,
        Vec3::new(run, top - 1.0, -3.0),
        Vec3::new(run + 20.0, top, 3.0),
    );
    top
}

/// Where a character stands on the plane of slope `degrees` rising along +x, with the plane
/// through (x, height): the lowest point of its capsule, which rests on the slope.
fn on_slope(x: f32, height: f32, degrees: f32, radius: f32) -> Vec3 {
    let a = degrees.to_radians();
    let normal = Vec3::new(-a.sin(), a.cos(), 0.0);
    Vec3::new(x, height, 0.0) + normal * (radius + SKIN) - Vec3::Y * radius
}

fn character(w: &mut PhysicsWorld, at: Vec3, id: u64) -> BodyId {
    w.add_character(CharacterDesc {
        position: at,
        settings: CharacterSettings::default(),
        owner: Owner::Entity(id),
        persistent_id: id,
    })
}

fn walk(velocity: Vec3) -> MovementIntent {
    MovementIntent {
        velocity,
        ..MovementIntent::default()
    }
}

fn tick(w: &mut PhysicsWorld) {
    w.move_characters();
    w.step();
}

fn feet(w: &PhysicsWorld, c: BodyId) -> Vec3 {
    w.pose(c).unwrap().position
}

fn mode(w: &PhysicsWorld, c: BodyId) -> MovementMode {
    w.character(c).unwrap().mode
}

/// Ticks until the character is past `x`, for at most `ticks` ticks; where it is then.
fn walk_until(w: &mut PhysicsWorld, c: BodyId, x: f32, ticks: usize) -> Vec3 {
    for _ in 0..ticks {
        tick(w);
        if feet(w, c).x > x {
            break;
        }
    }
    feet(w, c)
}

// req: ENG-PHYS-008
#[test]
fn a_character_climbs_0_30_m_stairs_and_a_40_degree_ramp() {
    for speed in [1.4, 5.0] {
        let mut w = world();
        floor(&mut w);
        let top = stairs(&mut w, 5, 0.30, 0.40);
        let c = character(&mut w, Vec3::new(-2.0, SKIN, 0.0), 1);
        w.set_intent(c, walk(Vec3::X * speed));
        let end = walk_until(&mut w, c, 3.0, 6 * 60);
        assert!(end.x > 3.0, "{speed} m/s: stuck on the stairs at {end}");
        assert!((end.y - top).abs() < 0.05, "{speed} m/s: not up: {end}");

        let mut w = world();
        floor(&mut w);
        let top = ramp(&mut w, 40.0, 3.0);
        let c = character(&mut w, Vec3::new(-2.0, SKIN, 0.0), 1);
        w.set_intent(c, walk(Vec3::X * speed));
        let end = walk_until(&mut w, c, 3.5, 8 * 60);
        assert!(end.x > 3.5, "{speed} m/s: stuck on the ramp at {end}");
        assert!((end.y - top).abs() < 0.05, "{speed} m/s: not up: {end}");
        assert_eq!(mode(&w, c), MovementMode::Grounded);
    }
}

// req: ENG-PHYS-008
#[test]
fn a_0_40_m_step_stops_a_character() {
    let mut w = world();
    floor(&mut w);
    block(
        &mut w,
        Vec3::new(1.0, -0.1, -3.0),
        Vec3::new(5.0, 0.40, 3.0),
    );
    let c = character(&mut w, Vec3::new(-1.0, SKIN, 0.0), 1);
    w.set_intent(c, walk(Vec3::X * 5.0));
    for _ in 0..(3 * 60) {
        tick(&mut w);
        let at = feet(&w, c);
        assert!(at.y < 0.05, "climbed the step: {at}");
        assert!(at.x < 1.0 - 0.3 + 0.01, "walked into the step: {at}");
    }
    assert_eq!(mode(&w, c), MovementMode::Grounded);
}

// req: ENG-PHYS-008
#[test]
fn a_character_slides_down_a_50_degree_ramp_while_walking_up_it() {
    let mut w = world();
    floor(&mut w);
    let top = ramp(&mut w, 50.0, 3.0);
    let a = 50f32.to_radians();
    let start = on_slope(2.0, 2.0 * a.tan(), 50.0, 0.3);
    let c = character(&mut w, start, 1);
    assert_eq!(
        mode(&w, c),
        MovementMode::Falling,
        "steep ground is no ground"
    );
    w.set_intent(c, walk(Vec3::X * 1.4));
    let mut highest = start.y;
    for _ in 0..(3 * 60) {
        tick(&mut w);
        highest = highest.max(feet(&w, c).y);
    }
    let end = feet(&w, c);
    assert!(
        highest < start.y + 0.01,
        "climbed to {highest} from {start}"
    );
    assert!(end.y < start.y - 1.0, "didn't slide: from {start} to {end}");
    assert!(end.y < top);
}

// req: ENG-PHYS-009
#[test]
fn a_character_running_down_0_30_m_stairs_and_a_40_degree_ramp_stays_grounded() {
    let mut w = world();
    floor(&mut w);
    let top = stairs(&mut w, 5, 0.30, 0.40);
    let c = character(&mut w, Vec3::new(3.0, top + SKIN, 0.0), 1);
    assert_eq!(mode(&w, c), MovementMode::Grounded);
    w.set_intent(c, walk(Vec3::X * -5.0));
    for t in 0..60 {
        tick(&mut w);
        let at = feet(&w, c);
        assert_eq!(mode(&w, c), MovementMode::Grounded, "tick {t} at {at}");
    }
    assert!(feet(&w, c).x < -1.0 && feet(&w, c).y < 0.05);

    let mut w = world();
    floor(&mut w);
    let top = ramp(&mut w, 40.0, 3.0);
    let c = character(&mut w, Vec3::new(5.0, top + SKIN, 0.0), 1);
    assert_eq!(mode(&w, c), MovementMode::Grounded);
    w.set_intent(c, walk(Vec3::X * -5.0));
    for t in 0..90 {
        tick(&mut w);
        let at = feet(&w, c);
        assert_eq!(mode(&w, c), MovementMode::Grounded, "tick {t} at {at}");
    }
    assert!(feet(&w, c).x < -1.0 && feet(&w, c).y < 0.05);
}

// req: ENG-PHYS-066
#[test]
fn a_character_stays_grounded_across_a_0_30_m_drop_and_falls_off_a_0_40_m_one() {
    for (drop, stays) in [(0.30, true), (0.40, false)] {
        let mut w = world();
        floor(&mut w);
        block(
            &mut w,
            Vec3::new(-6.0, -0.1, -3.0),
            Vec3::new(0.0, drop, 3.0),
        );
        let c = character(&mut w, Vec3::new(-2.0, drop + SKIN, 0.0), 1);
        w.set_intent(c, walk(Vec3::X * 5.0));
        let mut fell = false;
        for _ in 0..60 {
            tick(&mut w);
            fell |= mode(&w, c) == MovementMode::Falling;
        }
        assert_eq!(fell, !stays, "drop {drop}");
        assert!(feet(&w, c).y < 0.05, "drop {drop}: not down");
        assert_eq!(mode(&w, c), MovementMode::Grounded);
    }
}

// req: ENG-PHYS-010
#[test]
fn a_5_m_fall_sends_one_landing_with_the_integrated_impact_speed() {
    let mut w = world();
    floor(&mut w);
    // The capsule rests SKIN above the floor, so this falls exactly 5 m.
    let c = character(&mut w, Vec3::new(0.0, 5.0 + SKIN, 0.0), 1);
    assert_eq!(mode(&w, c), MovementMode::Falling);
    let mut landings = Vec::new();
    for _ in 0..(3 * 60) {
        tick(&mut w);
        landings.extend(w.take_landings());
    }
    assert_eq!(landings.len(), 1, "{landings:?}");
    assert_eq!(landings[0].body, c);

    // Tick by tick, semi-implicit Euler: the landing tick is the first whose move would
    // reach the floor, and the impact speed is the speed at its start.
    let (g, dt) = (f64::from(GRAVITY), f64::from(TICK));
    let (mut speed, mut fallen) = (0.0, 0.0);
    let impact = loop {
        let start = speed;
        speed += g * dt;
        fallen += speed * dt;
        if fallen >= 5.0 {
            break start;
        }
    };
    let measured = f64::from(landings[0].impact_speed);
    assert!((measured - impact).abs() <= 0.01, "{measured} vs {impact}");
    assert!((measured - 9.90).abs() <= 0.3, "{measured}");
}

// req: ENG-PHYS-067
#[test]
fn a_jump_peaks_at_the_jump_height() {
    let mut w = world();
    floor(&mut w);
    let c = character(&mut w, Vec3::new(0.0, SKIN, 0.0), 1);
    let start = feet(&w, c).y;
    w.set_intent(
        c,
        MovementIntent {
            jump: true,
            ..MovementIntent::default()
        },
    );
    let mut highest = start;
    for _ in 0..(2 * 60) {
        tick(&mut w);
        highest = highest.max(feet(&w, c).y);
    }
    assert!(
        (highest - start - 1.0).abs() <= 0.01,
        "apex {}",
        highest - start
    );
    assert_eq!(mode(&w, c), MovementMode::Grounded);
    assert_eq!(w.take_landings().len(), 1, "one jump, one landing");
}

// req: ENG-PHYS-011
#[test]
fn a_crouched_character_stands_only_once_it_leaves_a_low_ceiling() {
    let mut w = world();
    floor(&mut w);
    block(&mut w, Vec3::new(-5.0, 1.5, -3.0), Vec3::new(0.0, 2.0, 3.0));
    let c = character(&mut w, Vec3::new(-2.0, SKIN, 0.0), 1);
    w.set_intent(
        c,
        MovementIntent {
            crouch: true,
            ..MovementIntent::default()
        },
    );
    tick(&mut w);
    assert!(w.character(c).unwrap().crouched);

    // The stand request held under the ceiling.
    w.set_intent(c, MovementIntent::default());
    for _ in 0..60 {
        tick(&mut w);
        assert!(w.character(c).unwrap().crouched);
    }

    // Held while walking out: the standing capsule fits once its axis is a radius past the
    // ceiling's edge.
    w.set_intent(c, walk(Vec3::X * 1.0));
    let mut left = None;
    for t in 0..(4 * 60) {
        tick(&mut w);
        let crouched = w.character(c).unwrap().crouched;
        match left {
            None if feet(&w, c).x > 0.3 + 1.0e-3 => left = Some(t),
            None => assert!(crouched, "stood under the ceiling at {}", feet(&w, c)),
            Some(l) if t > l => {
                assert!(!crouched, "still crouched one tick after leaving");
                break;
            }
            Some(_) => {}
        }
    }
    assert!(left.is_some());
}

// req: ENG-PHYS-013
#[test]
fn a_player_walking_into_a_standing_npc_doesnt_push_it() {
    // The player moves first in one run and last in the other.
    for (player_id, npc_id) in [(1, 2), (2, 1)] {
        let mut w = world();
        floor(&mut w);
        let npc = character(&mut w, Vec3::new(0.0, SKIN, 0.0), npc_id);
        let player = character(&mut w, Vec3::new(-3.0, SKIN, 0.1), player_id);
        w.set_intent(player, walk(Vec3::X * 5.0));
        let start = feet(&w, npc);
        for _ in 0..(5 * 60) {
            tick(&mut w);
        }
        let moved = (feet(&w, npc) - start).length();
        assert!(moved < 0.01, "the NPC moved {moved} m");
        assert!(
            feet(&w, player).x > 0.5,
            "the player didn't slide around the NPC"
        );
    }
}

/// Runs `ticks` ticks and checks that no tick moves any of `characters` faster than the
/// push-out limit.
fn run_slowly(w: &mut PhysicsWorld, characters: &[BodyId], ticks: usize) {
    let limit = MAX_PUSH_OUT_SPEED * TICK + 1.0e-4;
    for t in 0..ticks {
        let before: Vec<Vec3> = characters.iter().map(|&c| feet(w, c)).collect();
        tick(w);
        for (&c, b) in characters.iter().zip(before) {
            let moved = (feet(w, c) - b).length();
            assert!(moved <= limit, "tick {t}: moved {moved} m");
        }
    }
}

// req: ENG-PHYS-042
#[test]
fn a_capsule_overlapping_a_wall_leaves_it_within_1_s_at_2_m_per_s() {
    let mut w = world();
    floor(&mut w);
    block(&mut w, Vec3::new(0.0, -0.1, -3.0), Vec3::new(2.0, 3.0, 3.0));
    // The capsule reaches 0.2 m into the wall.
    let npc = character(&mut w, Vec3::new(-0.1, SKIN, 0.0), 1);
    run_slowly(&mut w, &[npc], 60);
    let at = feet(&w, npc);
    assert!(at.x <= -0.3 + 1.0e-3, "still in the wall at {at}");
    assert!(at.y.abs() < 0.05);
}

// req: ENG-PHYS-042, ENG-PHYS-091
#[test]
fn a_player_teleported_onto_an_npc_and_the_npc_separate_within_1_s_along_x() {
    let mut w = world();
    floor(&mut w);
    let npc = character(&mut w, Vec3::new(0.0, SKIN, 0.0), 7);
    let player = character(&mut w, Vec3::new(5.0, SKIN, 0.0), 3);
    tick(&mut w);
    w.set_pose(player, Pose::at(Vec3::new(0.0, SKIN, 0.0)));
    run_slowly(&mut w, &[npc, player], 60);
    let (n, p) = (feet(&w, npc), feet(&w, player));
    assert!(n.x - p.x >= 0.6 - 1.0e-3, "not apart: {n} and {p}");
    assert!(n.z.abs() < 1.0e-4 && p.z.abs() < 1.0e-4, "left the x axis");
    // Each covered half the way.
    assert!((n.x + p.x).abs() < 0.01, "{n} and {p}");
}

// req: ENG-PHYS-091
#[test]
fn a_capsule_still_in_a_wall_after_2_s_is_reported_stuck_once() {
    let mut w = world();
    floor(&mut w);
    // 12 m thick and 10 m high: at 2 m/s, 2 s of push-out leave the capsule inside.
    block(
        &mut w,
        Vec3::new(0.0, -0.1, -10.0),
        Vec3::new(12.0, 10.0, 10.0),
    );
    // A thin wall the other capsule leaves within a second.
    block(
        &mut w,
        Vec3::new(20.0, -0.1, -3.0),
        Vec3::new(22.0, 3.0, 3.0),
    );
    let inside = Vec3::new(5.0, SKIN, 0.0);
    let stuck = character(&mut w, inside, 1);
    let free = character(&mut w, Vec3::new(19.9, SKIN, 0.0), 2);
    let ticks = (STUCK_AFTER / TICK).round() as usize;
    for t in 1..ticks {
        tick(&mut w);
        assert!(w.take_stuck().is_empty(), "tick {t}");
    }
    tick(&mut w);
    assert_eq!(w.take_stuck(), vec![stuck]);
    assert!(feet(&w, stuck).x > 0.3, "it got out at {}", feet(&w, stuck));
    // Once, though it stays in the wall a little longer.
    for _ in 0..ticks {
        tick(&mut w);
        assert!(w.take_stuck().is_empty());
    }
    assert!(feet(&w, free).x <= 19.7 + 1.0e-3);
    // A teleport back into the wall starts the count over.
    w.set_pose(stuck, Pose::at(inside));
    for _ in 1..ticks {
        tick(&mut w);
    }
    assert!(w.take_stuck().is_empty());
    tick(&mut w);
    assert_eq!(w.take_stuck(), vec![stuck]);
}

// req: ENG-PHYS-091
#[test]
fn a_rescue_point_is_the_nearest_navmesh_point_where_the_capsule_fits() {
    let mut w = world();
    floor(&mut w);
    block(
        &mut w,
        Vec3::new(0.0, -0.1, -10.0),
        Vec3::new(12.0, 10.0, 10.0),
    );
    for (x, z) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
        let input = w.tile_input(TileCoord { x, z }, NavAgent::default());
        w.insert_tile(input.build().unwrap()).unwrap();
    }
    let c = character(&mut w, Vec3::new(3.0, SKIN, 2.0), 1);
    // Recast leaves navmesh on the floor inside the wall, under the character's feet.
    let island = w.nearest_navmesh_point(feet(&w, c), Vec3::splat(1.0));
    assert!(island.is_some_and(|p| p.x > 2.0), "{island:?}");
    // The nearest point where it fits is beside the wall's face at x = 0.
    let q = w.rescue_point(c).unwrap();
    assert!(q.x < 0.0 && q.x > -0.5, "{q}");
    assert!((q.z - 2.0).abs() < 0.2 && q.y.abs() < 0.1, "{q}");
    // Another character standing there changes nothing: the push-out separates them.
    character(&mut w, q, 2);
    assert_eq!(w.rescue_point(c), Some(q));
}

// req: ENG-PHYS-074
#[test]
fn held_intents_give_the_walking_running_and_crouched_speeds() {
    let s = CharacterSettings::default();
    let cases = [
        (s.walking_speed, false, 1.4),
        (s.running_speed, false, 5.0),
        // A crouched character asked to run moves at the crouched speed.
        (s.running_speed, true, 1.0),
    ];
    for (asked, crouch, expected) in cases {
        let mut w = world();
        floor(&mut w);
        let c = character(&mut w, Vec3::new(-10.0, SKIN, 0.0), 1);
        let direction = Vec3::new(3.0, 0.0, 4.0) / 5.0;
        w.set_intent(
            c,
            MovementIntent {
                velocity: direction * asked,
                crouch,
                ..MovementIntent::default()
            },
        );
        for _ in 0..30 {
            tick(&mut w);
        }
        let start = feet(&w, c);
        for _ in 0..60 {
            tick(&mut w);
        }
        let speed = (feet(&w, c) - start).length();
        assert!(
            (speed - expected).abs() <= expected * 0.01,
            "{speed} m/s, expected {expected}"
        );
    }
}

// req: ENG-PHYS-006
#[test]
fn a_character_walks_through_a_trigger_and_a_water_body_detected_by_both() {
    let mut w = world();
    floor(&mut w);
    let sensor = |w: &mut PhysicsWorld, x: f32, layer: Layer| {
        let shape = Shape::Box {
            half_extents: Vec3::new(0.5, 1.0, 2.0),
        };
        w.add_body(BodyDesc::new(
            BodyKind::Static,
            Pose::at(Vec3::new(x, 1.0, 0.0)),
            shape,
            layer,
            scenery(1),
        ))
        .unwrap()
    };
    let trigger = sensor(&mut w, 2.0, Layer::TRIGGER);
    let water = sensor(&mut w, 5.0, Layer::WATER);
    let c = character(&mut w, Vec3::new(-1.0, SKIN, 0.0), 1);
    w.set_intent(c, walk(Vec3::X * 5.0));
    let (mut in_trigger, mut in_water) = (false, false);
    for _ in 0..(2 * 60) {
        tick(&mut w);
        in_trigger |= w.detected(trigger).iter().any(|(b, _)| *b == c);
        in_water |= w.detected(water).iter().any(|(b, _)| *b == c);
    }
    assert!(in_trigger && in_water);
    assert!(
        feet(&w, c).x > 8.5,
        "blocked at {}; it walks 10 m",
        feet(&w, c)
    );
}

// req: ENG-PHYS-095
#[test]
fn a_held_character_takes_no_gravity_and_no_intent_and_walks_once_released() {
    let mut w = world();
    let start = Vec3::new(0.0, 1.0, 0.0);
    let c = character(&mut w, start, 1);
    w.set_held(c, true);
    w.set_intent(c, walk(Vec3::X * 4.0));
    for _ in 0..60 {
        tick(&mut w);
    }
    assert!(feet(&w, c).distance(start) < 0.01, "{}", feet(&w, c));
    assert_eq!(w.is_held(c), Some(true));
    // The floor arrives 1 m under it; released, it falls onto it and walks.
    block(
        &mut w,
        Vec3::new(-20.0, -0.2, -20.0),
        Vec3::new(20.0, 0.0, 20.0),
    );
    w.set_held(c, false);
    for _ in 0..60 {
        tick(&mut w);
    }
    assert_eq!(mode(&w, c), MovementMode::Grounded);
    assert!(feet(&w, c).x > 3.0, "it walks: {}", feet(&w, c));
    assert!(feet(&w, c).y.abs() < 0.05, "on the floor: {}", feet(&w, c));
    // Held while another walks into it, it stays put as an obstacle.
    let ahead = feet(&w, c) + Vec3::X * 2.0;
    let wall = character(&mut w, ahead, 2);
    w.set_held(wall, true);
    let at = feet(&w, wall);
    for _ in 0..60 {
        tick(&mut w);
    }
    assert!(feet(&w, wall).distance(at) < 0.01, "{}", feet(&w, wall));
    assert!(feet(&w, c).x < at.x - 0.5, "blocked: {}", feet(&w, c));
    // One released while standing on ground is grounded at once.
    let d = character(&mut w, Vec3::new(-8.0, SKIN, 0.0), 3);
    w.set_held(d, true);
    w.set_held(d, false);
    assert_eq!(mode(&w, d), MovementMode::Grounded);
}

/// The ground snap leaves a capsule on top of the box it stands on, whether it was placed
/// touching it or a skin above, on a small box and on large ones. Parry's shape cast from a
/// start that touches a 40 m slab once found it 0.125 m down, and the snap sank the capsule
/// into the slab.
#[test]
fn a_capsule_placed_on_a_box_of_any_size_stays_on_its_top() {
    for half in [3.0, 20.0, 30.0] {
        for placed in [0.0, SKIN] {
            let mut w = world();
            block(
                &mut w,
                Vec3::new(-half, -0.2, -half),
                Vec3::new(half, 0.0, half),
            );
            let c = character(&mut w, Vec3::new(0.0, placed, 0.0), 1);
            for t in 0..120 {
                tick(&mut w);
                let y = feet(&w, c).y;
                assert!(
                    (-1.0e-3..=SKIN + 1.0e-3).contains(&y),
                    "{half} m half size, placed at {placed}: feet at {y} in tick {t}"
                );
                assert_eq!(mode(&w, c), MovementMode::Grounded);
            }
        }
    }
}

// req: ENG-PHYS-042
#[test]
fn a_player_teleported_beside_an_npc_at_its_height_and_the_npc_separate_within_1_s() {
    let mut w = world();
    floor(&mut w);
    let npc = character(&mut w, Vec3::new(0.3, SKIN, 0.0), 7);
    let player = character(&mut w, Vec3::new(5.0, SKIN, 0.0), 3);
    tick(&mut w);
    // Side by side at exactly the same height, 0.3 m into each other.
    w.set_pose(player, Pose::at(Vec3::new(0.0, SKIN, 0.0)));
    run_slowly(&mut w, &[npc, player], 60);
    let (n, p) = (feet(&w, npc), feet(&w, player));
    assert!(n.x - p.x >= 0.6 - 1.0e-3, "not apart: {n} and {p}");
    // Each covered half the way.
    assert!((n.x + p.x - 0.3).abs() < 0.01, "{n} and {p}");
}

#[test]
fn a_displacement_replaces_the_velocity_beyond_the_running_speed_and_a_turn_turns_the_facing() {
    let mut w = world();
    floor(&mut w);
    let c = character(&mut w, Vec3::new(0.0, SKIN, 0.0), 1);
    // 0.2 m per tick is 12 m/s, beyond the running speed; the velocity would walk along +x.
    w.set_intent(
        c,
        MovementIntent {
            displacement: Some(Vec3::new(0.0, 0.5, -0.2)),
            turn: 0.1,
            ..walk(Vec3::new(1.4, 0.0, 0.0))
        },
    );
    for _ in 0..10 {
        tick(&mut w);
    }
    let p = feet(&w, c);
    assert!(p.x.abs() < 1.0e-3 && (p.z + 2.0).abs() < 1.0e-3, "{p}");
    assert_eq!(mode(&w, c), MovementMode::Grounded);
    let facing = w.pose(c).unwrap().rotation;
    let turned = facing.angle_between(Quat::from_rotation_y(1.0));
    assert!(turned < 1.0e-3, "{facing:?}");
}
