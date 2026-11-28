use mudwright_core::math::Vec3;

use crate::nav::crowd::tests::{SECOND, at, build, flat, npc, step, street, tile};
use crate::nav::tests::{block, ground, world};
use crate::{BodyId, NavState, PhysicsWorld};

/// The corridor's center line, along X, and its west and east ends.
const LINE: f32 = 13.0;
const WEST: f32 = 6.0;
const EAST: f32 = 20.0;

/// A corridor 1 m wide along X, z 12.5–13.5 and x 6–20, that is the only way between the
/// open ground west and east of it, with an alcove 2 m long and 1.5 m deep in its north wall
/// at x `alcove`–`alcove` + 2, or none.
fn corridor(alcove: Option<f32>) -> PhysicsWorld {
    let mut w = world();
    ground(&mut w, "c");
    block(
        &mut w,
        "c",
        Vec3::new(WEST, 0.0, -5.0),
        Vec3::new(EAST, 3.0, LINE - 0.5),
    );
    match alcove {
        Some(x) => {
            for (x0, x1, z0) in [(WEST, x, 0.5), (x, x + 2.0, 2.0), (x + 2.0, EAST, 0.5)] {
                block(
                    &mut w,
                    "c",
                    Vec3::new(x0, 0.0, LINE + z0),
                    Vec3::new(x1, 3.0, 31.0),
                );
            }
        }
        None => {
            block(
                &mut w,
                "c",
                Vec3::new(WEST, 0.0, LINE + 0.5),
                Vec3::new(EAST, 3.0, 31.0),
            );
        }
    }
    build(&mut w, &[tile(0, 0)]);
    w
}

/// Whether a capsule center at `p` lies in the alcove, beyond the corridor's north wall.
fn in_alcove(p: Vec3) -> bool {
    p.z > LINE + 0.5
}

/// Its speed along X over the last tick, from where it stood before.
fn speed_x(w: &PhysicsWorld, id: BodyId, before: Vec3) -> f32 {
    (at(w, id).x - before.x).abs() * SECOND as f32
}

// req: ENG-PHYS-077
#[test]
fn a_standing_npc_steps_into_an_alcove_for_a_navigating_one_and_returns() {
    let mut w = corridor(Some(12.0));
    let walker = npc(&mut w, 10, Vec3::new(3.0, 0.0, LINE));
    let home = Vec3::new(13.0, 0.0, LINE);
    let stander = npc(&mut w, 20, home);
    let target = Vec3::new(23.0, 0.0, LINE);
    w.set_nav_target(walker, Some(target));
    let mut stopped = None;
    let mut aside = None;
    let mut back = false;
    for t in 0..30 * SECOND {
        let before = at(&w, walker);
        step(&mut w);
        let p = at(&w, walker);
        if stopped.is_none() && p.x > 8.0 && speed_x(&w, walker, before) < 0.1 {
            stopped = Some(t);
        }
        if aside.is_none() && in_alcove(at(&w, stander)) {
            aside = Some(t);
        }
        assert!(flat(p, at(&w, stander)) >= 0.6, "tick {t}: they touched");
        if w.nav_state(walker) == Some(NavState::Arrived) && w.nav_state(stander).is_none() {
            back = true;
            break;
        }
    }
    let (stopped, aside) = (stopped.unwrap(), aside.unwrap());
    assert!(
        aside <= stopped + 2 * SECOND,
        "in the alcove {} s after the other stopped",
        (aside as f32 - stopped as f32) / SECOND as f32
    );
    assert!(back, "never back, or the other never arrived");
    assert!(flat(at(&w, walker), target) <= 0.1);
    let p = at(&w, stander);
    assert!(flat(p, home) <= 0.5, "back at {p}");
}

// req: ENG-PHYS-077
#[test]
fn an_engaged_standing_npc_stays_and_the_navigating_one_re_plans_once_and_waits_in_front_of_it() {
    let mut w = corridor(Some(12.0));
    let walker = npc(&mut w, 10, Vec3::new(3.0, 0.0, LINE));
    let home = Vec3::new(13.0, 0.0, LINE);
    let stander = npc(&mut w, 20, home);
    w.set_nav_fixed(stander, true);
    let target = Vec3::new(23.0, 0.0, LINE);
    w.set_nav_target(walker, Some(target));
    for t in 0..30 * SECOND {
        step(&mut w);
        assert_eq!(at(&w, stander).with_y(0.0), home.with_y(0.0), "tick {t}");
        assert_ne!(w.nav_state(stander), Some(NavState::SteppingAside));
        assert!(flat(at(&w, walker), home) >= 0.6, "tick {t}: they touched");
        if w.nav_state(walker) == Some(NavState::Arrived) {
            break;
        }
    }
    // The 1 m corridor leaves no room to pass an NPC standing in it, so it plans around once
    // and then waits in front of it, short of arriving.
    let p = at(&w, walker);
    assert!(w.nav_detours(walker) >= 1, "never planned around it");
    assert_eq!(w.nav_state(walker), Some(NavState::Walking), "at {p}");
    assert!(p.x < home.x && flat(p, home) <= 2.0, "at {p}");
}

// req: ENG-PHYS-096
#[test]
fn of_two_npcs_head_on_in_a_corridor_the_higher_id_steps_into_the_alcove() {
    // The alcove lies a little east of where they meet.
    let mut w = corridor(Some(14.5));
    let low = npc(&mut w, 10, Vec3::new(8.0, 0.0, LINE));
    let high = npc(&mut w, 20, Vec3::new(18.0, 0.0, LINE));
    w.set_nav_target(low, Some(Vec3::new(23.0, 0.0, LINE)));
    w.set_nav_target(high, Some(Vec3::new(3.0, 0.0, LINE)));
    let mut met = None;
    let mut passed = None;
    let (mut low_aside, mut high_aside) = (false, false);
    for t in 0..40 * SECOND {
        let before = (at(&w, low), at(&w, high));
        step(&mut w);
        let (l, h) = (at(&w, low), at(&w, high));
        if met.is_none() && speed_x(&w, low, before.0) < 0.1 && speed_x(&w, high, before.1) < 0.1 {
            met = Some(t);
        }
        low_aside |= in_alcove(l);
        high_aside |= in_alcove(h);
        assert!(flat(l, h) >= 0.6, "tick {t}: they touched");
        if passed.is_none() && l.x > h.x {
            passed = Some(t);
        }
        if w.nav_state(low) == Some(NavState::Arrived)
            && w.nav_state(high) == Some(NavState::Arrived)
        {
            break;
        }
    }
    let (met, passed) = (met.unwrap(), passed.unwrap());
    assert!(
        passed <= met + 10 * SECOND,
        "passed {} s after they met",
        (passed - met) as f32 / SECOND as f32
    );
    assert!(high_aside && !low_aside);
    assert_eq!(w.nav_state(low), Some(NavState::Arrived));
    assert_eq!(w.nav_state(high), Some(NavState::Arrived));
}

// req: ENG-PHYS-092
#[test]
fn an_npc_blocked_by_the_player_in_a_street_plans_around_them_after_3_s() {
    let mut w = street();
    let player = npc(&mut w, 1, Vec3::new(20.0, 0.0, 2.0));
    w.set_nav_fixed(player, true);
    // It starts just in front of the player, heading straight at them.
    let id = npc(&mut w, 10, Vec3::new(19.2, 0.0, 2.0));
    let target = Vec3::new(30.0, 0.0, 2.0);
    w.set_nav_target(id, Some(target));
    let mut stopped = None;
    let mut detoured = None;
    for t in 0..30 * SECOND {
        let before = at(&w, id);
        step(&mut w);
        if stopped.is_none() && t > 0 && speed_x(&w, id, before) < 0.1 {
            stopped = Some(t);
        }
        if detoured.is_none() && w.nav_detours(id) > 0 {
            detoured = Some(t);
        }
        assert!(flat(at(&w, id), at(&w, player)) >= 0.6, "tick {t}: touched");
        if w.nav_state(id) == Some(NavState::Arrived) {
            break;
        }
    }
    let (stopped, detoured) = (stopped.unwrap(), detoured.unwrap());
    let after = (detoured - stopped) as f32 / SECOND as f32;
    assert!(
        (2.95..=3.1).contains(&after),
        "planned around {after} s after it stopped"
    );
    assert_eq!(w.nav_state(id), Some(NavState::Arrived));
    assert!(flat(at(&w, id), target) <= 0.1);
}

// req: ENG-PHYS-092
#[test]
fn an_npc_blocked_by_the_player_in_a_corridor_with_no_other_way_waits() {
    let mut w = corridor(None);
    let player = npc(&mut w, 1, Vec3::new(13.0, 0.0, LINE));
    w.set_nav_fixed(player, true);
    let id = npc(&mut w, 10, Vec3::new(3.0, 0.0, LINE));
    w.set_nav_target(id, Some(Vec3::new(23.0, 0.0, LINE)));
    for t in 0..20 * SECOND {
        step(&mut w);
        assert!(at(&w, id).x < 13.0 - 0.6, "tick {t}: passed the player");
    }
    assert!(flat(at(&w, id), at(&w, player)) <= 2.0, "waits too far off");
    assert_eq!(w.nav_detours(id), 0);
}
