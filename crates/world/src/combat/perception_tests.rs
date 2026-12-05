//! Hostility, perception, and opponent tracking in the attack tests' yard: what NPCs see and
//! hear, known opponents, combat states and their timers, and combat's logic.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::f32::consts::PI;
use std::rc::Rc;

use mudwright_content::RunValue;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform};

use crate::access::lend;
use crate::combat::attack::tests::{Arena, PARK, PLAYER, Recorded, arena, block, window_ticks};
use crate::combat::{
    COMBAT_REASON, CombatState, Combatant, HostilityCheck, Perceived, SightCheck, calm,
    combat_state, known_opponents, send_noise,
};
use crate::dialogue::{CONVERSATION_REASON, end_conversation_now};
use crate::npc::{Engaged, FullySimulated, SimSettings};

/// Ticks in 0.5 s, the test style's reaction time.
const REACTION: usize = 30;

/// Makes `from` hostile to `to` exactly where `check` says so.
fn hostility(a: &mut Arena, check: impl Fn(u64, u64) -> bool + 'static) {
    a.s.f
        .world
        .insert_resource(HostilityCheck(Box::new(move |_, from, to| check(from, to))));
}

fn state(a: &Arena, e: Entity) -> CombatState {
    combat_state(&a.s.f.world, e)
}

fn known(a: &Arena, e: Entity) -> Vec<u64> {
    known_opponents(&a.s.f.world, e)
        .iter()
        .map(|o| o.id)
        .collect()
}

fn seen(a: &Arena, e: Entity) -> Vec<u64> {
    a.s.f
        .world
        .get::<Perceived>(e)
        .map(|p| p.seen.iter().map(|s| s.0).collect())
        .unwrap_or_default()
}

/// Turns `e` to face `yaw` radians from -Z, counterclockwise seen from above.
fn face(a: &mut Arena, e: Entity, yaw: f32) {
    a.s.f.world.get_mut::<Transform>(e).unwrap().rotation = Quat::from_rotation_y(yaw);
}

fn engaged(a: &Arena, e: Entity) -> bool {
    a.s.f
        .world
        .get::<Engaged>(e)
        .is_some_and(|en| en.reasons.contains(COMBAT_REASON))
}

/// Ticks until `e` is in `wanted`, at most `limit` ticks; the ticks it took.
fn until(a: &mut Arena, e: Entity, wanted: CombatState, limit: usize) -> Option<usize> {
    (1..=limit).find(|_| {
        a.s.tick();
        state(a, e) == wanted
    })
}

fn effect(a: &mut Arena, name: &str, ids: &[u64]) {
    let args = ids.iter().map(|id| RunValue::Entity(*id)).collect();
    a.s.effect(name, args);
}

/// A watcher at 6 m in front of the player, facing away from it, Fighting an opponent 3 m
/// further on, which it sees; `still` says whether the watcher is still hostile to it.
fn fight() -> (Arena, Entity, Entity, Rc<Cell<bool>>) {
    let mut a = arena(
        &[
            ("w", Vec3::new(0.0, 0.0, -6.0)),
            ("o", Vec3::new(0.0, 0.0, -9.0)),
        ],
        |_| {},
    );
    let (w, o) = (a.dummy("w"), a.dummy("o"));
    let (wid, oid) = (a.id(w), a.id(o));
    let still = Rc::new(Cell::new(true));
    let s = still.clone();
    hostility(&mut a, move |from, to| from == wid && to == oid && s.get());
    assert!(until(&mut a, w, CombatState::Fighting, REACTION + 4).is_some());
    assert_eq!(known(&a, w), vec![oid]);
    (a, w, o, still)
}

// req: ENG-CMB-016
#[test]
fn an_npc_sees_a_target_only_inside_its_cone_and_distance_with_a_clear_line() {
    // The dummy's sight distance is 20 m and its view cone the engine's 120°. Each case
    // starts in a fresh yard, the target parked out of sight.
    for (x, z, sees, case) in [
        (2.0, 0.0, true, "inside the cone and distance in the open"),
        (8.0, 12.0, false, "outside the cone"),
        (0.0, -15.0, false, "beyond the distance"),
        (-7.0, 0.0, false, "behind a wall"),
    ] {
        let wall = |p: &mut _| block(p, Vec3::new(-6.0, 0.0, 3.0), Vec3::new(-3.0, 3.0, 4.0));
        let mut a = arena(
            &[
                ("w", Vec3::new(0.0, 0.0, 10.0)),
                ("t", Vec3::new(PARK, 0.0, 20.0)),
            ],
            wall,
        );
        let (w, t) = (a.dummy("w"), a.dummy("t"));
        let tid = a.id(t);
        hostility(&mut a, move |_, to| to == tid);
        a.s.ticks(8);
        assert!(!seen(&a, w).contains(&tid), "parked: {case}");
        assert!(known(&a, w).is_empty(), "parked: {case}");
        a.put(t, x, z);
        let ticks = if sees { 4 } else { 8 };
        let saw = (0..ticks).any(|_| {
            a.s.tick();
            seen(&a, w).contains(&tid)
        });
        assert_eq!(saw, sees, "{case}");
        if sees {
            assert_eq!(known(&a, w), vec![tid], "a hostile target it sees is known");
        }
    }
}

// req: ENG-CMB-017
#[test]
fn a_noise_is_heard_through_a_wall_within_its_radius_only() {
    let mut a = arena(
        &[
            ("near", Vec3::new(9.0, 0.0, -10.0)),
            ("far", Vec3::new(11.0, 0.0, -10.0)),
            ("t", Vec3::new(0.0, 0.0, -10.0)),
        ],
        |p| block(p, Vec3::new(3.0, 0.0, -20.0), Vec3::new(4.0, 3.0, 0.0)),
    );
    let (near, far, t) = (a.dummy("near"), a.dummy("far"), a.dummy("t"));
    let tid = a.id(t);
    hostility(&mut a, move |_, to| to == tid);
    a.s.ticks(8);
    assert_eq!(state(&a, near), CombatState::Calm);
    send_noise(&a.s.f.world, a.feet(t), 10.0, tid);
    a.s.tick();
    assert_eq!(
        state(&a, near),
        CombatState::Alerted,
        "at 9 m, behind the wall"
    );
    a.s.ticks(60);
    assert_eq!(state(&a, far), CombatState::Calm, "at 11 m");
}

// req: ENG-CMB-018
#[test]
fn being_hit_counts_as_seeing_the_attacker() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let (p, d) = (a.player, a.dummy("d"));
    hostility(&mut a, |_, to| to == PLAYER);
    a.s.ticks(8);
    assert!(known(&a, d).is_empty(), "it faces away from the player");
    a.start(p, "bash").unwrap();
    while a.hits().is_empty() {
        a.s.tick();
    }
    assert_eq!(
        known(&a, d),
        vec![PLAYER],
        "the hit makes the attacker known"
    );
    a.s.ticks(REACTION - 1);
    assert_eq!(state(&a, d), CombatState::Calm, "during its reaction time");
    a.s.tick();
    assert_eq!(state(&a, d), CombatState::Fighting);
    assert_eq!(known(&a, d), vec![PLAYER]);
}

// req: ENG-CMB-015, ENG-CMB-075
#[test]
fn with_the_default_hostility_an_npc_seen_and_hit_by_the_player_stays_calm() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let (p, d) = (a.player, a.dummy("d"));
    face(&mut a, d, std::f32::consts::PI);
    let mut saw = false;
    for tick in 0..3600 {
        if tick % 360 == 0 {
            a.start(p, "bash").unwrap();
        }
        a.s.tick();
        saw |= seen(&a, d).contains(&PLAYER);
        assert_eq!(state(&a, d), CombatState::Calm, "tick {tick}");
        assert!(known(&a, d).is_empty(), "tick {tick}");
    }
    assert!(saw, "it sees the player");
    assert_eq!(a.targets(), vec![a.id(d); 10], "hit tests ignore hostility");
}

// req: ENG-CMB-057
#[test]
fn hostility_is_checked_in_each_direction() {
    let mut a = arena(
        &[
            ("guard", Vec3::new(0.0, 0.0, -6.0)),
            ("thief", Vec3::new(0.0, 0.0, -7.5)),
        ],
        |_| {},
    );
    let (guard, thief) = (a.dummy("guard"), a.dummy("thief"));
    let (gid, tid) = (a.id(guard), a.id(thief));
    hostility(&mut a, move |from, to| from == gid && to == tid);
    face(&mut a, thief, std::f32::consts::PI);
    assert!(until(&mut a, guard, CombatState::Fighting, REACTION + 4).is_some());
    assert_eq!(known(&a, guard), vec![tid]);
    a.arm(guard);
    a.start(guard, "bash").unwrap();
    let mut saw = false;
    for _ in 0..90 {
        a.s.tick();
        saw |= seen(&a, thief).contains(&gid);
        assert_eq!(state(&a, thief), CombatState::Calm);
        assert!(known(&a, thief).is_empty());
    }
    assert_eq!(a.targets(), vec![tid], "the guard hits the thief");
    assert!(saw, "the thief sees the guard");
}

// req: ENG-CMB-071
#[test]
fn a_noise_alerts_without_making_a_known_opponent_until_the_cause_is_seen() {
    let mut a = arena(
        &[
            ("n", Vec3::new(0.0, 0.0, -10.0)),
            ("s", Vec3::new(0.0, 0.0, -4.0)),
        ],
        |_| {},
    );
    let (n, s) = (a.dummy("n"), a.dummy("s"));
    let sid = a.id(s);
    hostility(&mut a, move |_, to| to == sid);
    a.s.ticks(8);
    // It can't see the cause, though it turns toward the noise.
    a.s.f
        .world
        .insert_resource(SightCheck(Box::new(|_, _, _| false)));
    send_noise(&a.s.f.world, a.feet(s), 20.0, sid);
    for _ in 0..60 {
        a.s.tick();
        assert_eq!(state(&a, n), CombatState::Alerted);
        assert!(known(&a, n).is_empty());
    }
    a.s.f.world.remove_resource::<SightCheck>();
    face(&mut a, n, std::f32::consts::PI);
    a.s.ticks(4);
    assert_eq!(known(&a, n), vec![sid], "once it sees the cause");
}

// req: ENG-CMB-055
#[test]
fn the_noise_effect_sounds_at_its_entity() {
    let mut a = arena(
        &[
            ("near", Vec3::new(7.0, 0.0, -10.0)),
            ("far", Vec3::new(-9.0, 0.0, -10.0)),
            ("t", Vec3::new(0.0, 0.0, -10.0)),
        ],
        |_| {},
    );
    let (near, far, t) = (a.dummy("near"), a.dummy("far"), a.dummy("t"));
    let tid = a.id(t);
    hostility(&mut a, move |_, to| to == tid);
    a.s.ticks(8);
    a.s.effect("noise", vec![RunValue::Entity(tid), RunValue::Float(8.0)]);
    a.s.tick();
    assert_eq!(state(&a, near), CombatState::Alerted, "at 7 m");
    assert_eq!(state(&a, far), CombatState::Calm, "at 9 m");
}

// req: ENG-CMB-045
#[test]
fn an_npc_drops_an_inert_opponent_and_searches() {
    let (mut a, w, o, _) = fight();
    let oid = a.id(o);
    effect(&mut a, "set_inert", &[oid]);
    let ticks = until(&mut a, w, CombatState::Searching, 4);
    assert!(ticks.is_some(), "dropped within 4 ticks");
    assert!(known(&a, w).is_empty());
}

// req: ENG-CMB-045
#[test]
fn an_npc_drops_an_opponent_no_longer_hostile_and_searches() {
    let (mut a, w, _, still) = fight();
    still.set(false);
    assert!(until(&mut a, w, CombatState::Searching, 4).is_some());
    assert!(known(&a, w).is_empty());
}

// req: ENG-CMB-070
#[test]
fn a_searching_npc_returns_to_calm_once_its_search_time_passes() {
    let (mut a, w, o, _) = fight();
    let (wid, oid) = (a.id(w), a.id(o));
    let in_combat = |a: &mut Arena| a.s.query("in_combat", vec![RunValue::Entity(wid)]);
    assert_eq!(in_combat(&mut a), RunValue::Bool(true), "Fighting");
    effect(&mut a, "set_inert", &[oid]);
    until(&mut a, w, CombatState::Searching, 4).unwrap();
    let mut searching = 0;
    while state(&a, w) == CombatState::Searching {
        assert_eq!(in_combat(&mut a), RunValue::Bool(true), "Searching");
        a.s.tick();
        searching += 1;
        assert!(searching <= 700);
    }
    assert!((599..=601).contains(&searching), "{searching} ticks");
    assert_eq!(state(&a, w), CombatState::Calm);
    assert_eq!(in_combat(&mut a), RunValue::Bool(false), "Calm");
}

// req: ENG-CMB-060
#[test]
fn in_combat_holds_exactly_while_fighting_or_searching() {
    let mut a = arena(
        &[
            ("w", Vec3::new(0.0, 0.0, -6.0)),
            ("o", Vec3::new(PARK, 0.0, 0.0)),
        ],
        |_| {},
    );
    let (w, o) = (a.dummy("w"), a.dummy("o"));
    let (wid, oid) = (a.id(w), a.id(o));
    hostility(&mut a, move |from, to| from == wid && to == oid);
    let mut states = Vec::new();
    for tick in 0..800 {
        // A scripted fight: a noise, the opponent coming into view, and its fall.
        match tick {
            5 => send_noise(&a.s.f.world, a.feet(o), 20.0, oid),
            10 => a.put(o, 0.0, -9.0),
            100 => effect(&mut a, "set_inert", &[oid]),
            _ => {}
        }
        a.s.tick();
        let s = state(&a, w);
        let fighting = matches!(s, CombatState::Fighting | CombatState::Searching);
        let in_combat = a.s.query("in_combat", vec![RunValue::Entity(wid)]);
        assert_eq!(in_combat, RunValue::Bool(fighting), "tick {tick}: {s:?}");
        if states.last() != Some(&s) {
            states.push(s);
        }
    }
    use CombatState::*;
    assert_eq!(states, vec![Calm, Alerted, Fighting, Searching, Calm]);
}

// req: ENG-CMB-048
#[test]
fn an_npc_enters_fighting_once_its_reaction_time_passes() {
    let mut a = arena(
        &[
            ("w", Vec3::new(0.0, 0.0, -6.0)),
            ("t", Vec3::new(PARK, 0.0, 0.0)),
        ],
        |_| {},
    );
    let (w, t) = (a.dummy("w"), a.dummy("t"));
    let tid = a.id(t);
    hostility(&mut a, move |_, to| to == tid);
    a.s.ticks(8);
    a.put(t, 0.0, -9.0);
    let ticks = until(&mut a, w, CombatState::Fighting, 60).unwrap();
    assert!((30..=34).contains(&ticks), "{ticks} ticks");
    // Seen again, then gone from sight and dropped before its reaction time passes.
    let mut a = arena(
        &[
            ("w", Vec3::new(0.0, 0.0, -6.0)),
            ("t", Vec3::new(PARK, 0.0, 0.0)),
        ],
        |_| {},
    );
    let (w, t) = (a.dummy("w"), a.dummy("t"));
    let tid = a.id(t);
    hostility(&mut a, move |_, to| to == tid);
    a.s.ticks(8);
    a.put(t, 0.0, -9.0);
    a.s.ticks(10);
    assert_eq!(known(&a, w), vec![tid]);
    a.put(t, PARK, 0.0);
    effect(&mut a, "set_inert", &[tid]);
    assert_eq!(until(&mut a, w, CombatState::Fighting, 120), None);
    assert!(known(&a, w).is_empty());
}

// req: ENG-CMB-031
#[test]
fn provoke_makes_a_hostile_target_known_at_once() {
    let mut a = arena(
        &[
            ("n", Vec3::new(0.0, 0.0, -10.0)),
            ("t", Vec3::new(0.0, 0.0, -4.0)),
            ("friend", Vec3::new(PARK, 0.0, -4.0)),
        ],
        |_| {},
    );
    let (n, t, friend) = (a.dummy("n"), a.dummy("t"), a.dummy("friend"));
    let (nid, tid, fid) = (a.id(n), a.id(t), a.id(friend));
    hostility(&mut a, move |_, to| to == tid);
    a.s.ticks(8);
    effect(&mut a, "provoke", &[nid, fid]);
    a.s.ticks(60);
    assert_eq!(state(&a, n), CombatState::Calm, "not hostile");
    assert!(known(&a, n).is_empty());
    effect(&mut a, "provoke", &[nid, tid]);
    assert_eq!(known(&a, n), vec![tid], "at once, unseen");
    a.s.ticks(REACTION);
    assert_eq!(state(&a, n), CombatState::Fighting);
}

// req: ENG-CMB-032
#[test]
fn calm_forgets_every_opponent() {
    let mut a = arena(
        &[
            ("n", Vec3::new(0.0, 0.0, -10.0)),
            ("t", Vec3::new(0.0, 0.0, -4.0)),
        ],
        |_| {},
    );
    let (n, t) = (a.dummy("n"), a.dummy("t"));
    let (nid, tid) = (a.id(n), a.id(t));
    hostility(&mut a, move |_, to| to == tid);
    effect(&mut a, "provoke", &[nid, tid]);
    a.s.ticks(REACTION + 1);
    assert_eq!(state(&a, n), CombatState::Fighting);
    // Its opponent is out of sight.
    a.s.f
        .world
        .insert_resource(SightCheck(Box::new(|_, _, _| false)));
    effect(&mut a, "calm", &[nid]);
    assert_eq!(state(&a, n), CombatState::Calm);
    assert!(known(&a, n).is_empty());
    for _ in 0..600 {
        a.s.tick();
        assert_eq!(state(&a, n), CombatState::Calm);
    }
}

// req: ENG-CMB-021
#[test]
fn combat_engages_through_the_reaction_time_and_while_fighting_or_searching() {
    let (mut a, w, o, _) = fight();
    assert!(engaged(&a, w), "Fighting");
    let oid = a.id(o);
    effect(&mut a, "set_inert", &[oid]);
    until(&mut a, w, CombatState::Searching, 4).unwrap();
    assert!(engaged(&a, w), "Searching");
    until(&mut a, w, CombatState::Calm, 700).unwrap();
    assert!(!engaged(&a, w), "gone in the tick Searching ends");
    // A known opponent during the reaction time.
    let mut a = arena(
        &[
            ("n", Vec3::new(0.0, 0.0, -10.0)),
            ("t", Vec3::new(0.0, 0.0, -4.0)),
        ],
        |_| {},
    );
    let (n, t) = (a.dummy("n"), a.dummy("t"));
    let (nid, tid) = (a.id(n), a.id(t));
    let still = Rc::new(Cell::new(true));
    let s = still.clone();
    hostility(&mut a, move |_, to| to == tid && s.get());
    a.s.ticks(8);
    send_noise(&a.s.f.world, a.feet(t), 20.0, tid);
    a.s.tick();
    assert_eq!(state(&a, n), CombatState::Alerted);
    assert!(!engaged(&a, n), "Alerted with no known opponent");
    effect(&mut a, "provoke", &[nid, tid]);
    a.s.ticks(2);
    assert!(engaged(&a, n), "a known opponent during the reaction time");
    still.set(false);
    a.s.ticks(4);
    assert!(known(&a, n).is_empty());
    assert!(!engaged(&a, n), "gone once it is dropped");
}

// req: ENG-CMB-051
#[test]
fn calm_leaves_an_npc_in_a_conversation_engaged_by_it_until_the_conversation_ends() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -2.0))], |_| {});
    let d = a.dummy("d");
    let did = a.id(d);
    face(&mut a, d, PI);
    let hostile = Rc::new(Cell::new(true));
    let h = hostile.clone();
    hostility(&mut a, move |from, to| {
        from == did && to == PLAYER && h.get()
    });
    effect(&mut a, "start_conversation", &[did]);
    // From here only engagement keeps it fully simulated.
    {
        let mut s = a.s.f.world.resource_mut::<SimSettings>();
        s.radius = 0.0;
        s.margin = 0.0;
    }
    assert!(until(&mut a, d, CombatState::Fighting, REACTION + 4).is_some());
    let reasons = |a: &Arena| {
        a.s.f
            .world
            .get::<Engaged>(d)
            .map(|e| e.reasons.clone())
            .unwrap_or_default()
    };
    let both = BTreeSet::from([COMBAT_REASON.to_owned(), CONVERSATION_REASON.to_owned()]);
    assert_eq!(reasons(&a), both);
    // A surrender in the conversation: no longer hostile, and calmed.
    hostile.set(false);
    effect(&mut a, "calm", &[did]);
    let talking = BTreeSet::from([CONVERSATION_REASON.to_owned()]);
    for tick in 0..120 {
        a.s.tick();
        assert_eq!(state(&a, d), CombatState::Calm, "tick {tick}");
        assert_eq!(reasons(&a), talking, "tick {tick}");
        assert!(a.s.f.world.has::<FullySimulated>(d), "tick {tick}");
    }
    // The conversation ends, and with it full simulation, at the next selection.
    lend(&mut a.s.f.world, &mut a.s.f.streaming, end_conversation_now);
    assert!(a.s.f.world.get::<Engaged>(d).is_none());
    let interval = a.s.f.world.resource::<SimSettings>().interval as usize;
    let left = (1..=interval + 1).find(|_| {
        a.s.tick();
        !a.s.f.world.has::<FullySimulated>(d)
    });
    assert!(left.is_some(), "still fully simulated");
}

// req: ENG-CMB-047
#[test]
fn a_time_skip_doesnt_advance_the_search_time() {
    let mut a = arena(&[("n", Vec3::new(0.0, 0.0, -10.0))], |_| {});
    let n = a.dummy("n");
    let search = 20 * 60;
    a.s.f.world.insert(
        n,
        Combatant {
            state: 3,
            search,
            ..Combatant::default()
        },
    );
    assert_eq!(state(&a, n), CombatState::Searching);
    crate::timeskip::skip_time(&a.s.f.world, 2 * 60 * 60 * 1000);
    a.s.tick();
    let left = a.s.f.world.get::<Combatant>(n).unwrap().search;
    assert_eq!(left, search - 1, "one tick ran");
    assert_eq!(state(&a, n), CombatState::Searching);
}

// req: ENG-CMB-001
#[test]
fn a_hit_on_an_npc_that_knows_the_attacker_changes_only_where_it_was_last_perceived() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let (p, d) = (a.player, a.dummy("d"));
    let did = a.id(d);
    hostility(&mut a, |_, to| to == PLAYER);
    effect(&mut a, "provoke", &[did, PLAYER]);
    a.s.ticks(REACTION + 1);
    assert_eq!(state(&a, d), CombatState::Fighting);
    let (open, _) = window_ticks(&mut a, p, "bash");
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    a.s.ticks(30);
    a.start(p, "bash").unwrap();
    a.s.ticks(open - 1);
    let others = |a: &Arena| -> Vec<_> {
        let mut all = a.s.f.world.serialize_entity(d);
        all.retain(|(name, _)| *name != "combatant");
        all
    };
    let mut before = a.s.f.world.get::<Combatant>(d).unwrap().clone();
    let rest = others(&a);
    a.s.tick();
    assert_eq!(a.hits().len(), 1, "one hit event");
    assert_eq!(others(&a), rest);
    let after = a.s.f.world.get::<Combatant>(d).unwrap().clone();
    assert_eq!(after.opponents[0].unseen, 0, "perceived in this tick");
    before.opponents[0].unseen = 0;
    before.opponents[0].position = after.opponents[0].position;
    assert_eq!(after, before);
}

#[test]
fn calm_through_the_rust_api_clears_the_state() {
    let (mut a, w, _, _) = fight();
    calm(&mut a.s.f.world, w);
    assert!(a.s.f.world.get::<Combatant>(w).is_none());
    assert!(!engaged(&a, w));
}
