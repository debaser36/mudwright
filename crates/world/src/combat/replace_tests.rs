//! A game's own combat AI and player attacks in place of the engine's (ENG-CMB, Rust API): the
//! engine's opponent tracking, combat behavior, weapon choice, and player-attack system
//! removed, and minimal replacements that use only what the crate makes public, as a game
//! sees it in `mudwright_world::combat`.

use std::f32::consts::PI;

use log::Level;
use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Phase, ScheduleBuilder, Transform, World};

use super::attack::tests::{Arena, PLAYER, arena_built, placed_as};
use super::behavior::tests::{face, hostility};
use super::player::tests::actions;
use crate::combat::{
    ATTACK_CUES, Attacking, COMBAT_BEHAVIOR, COMBAT_REASON, CombatSettings, CombatState,
    OPPONENT_TRACKING, PLAYER_ATTACK, Perceived, WEAPON_CHOICE, acquire_slot, add_opponent,
    combat_state, hostile, known_opponents, register_player_attack, release_slot, set_combat_state,
    slot_holders, start_attack,
};
use crate::npc::Engaged;
use crate::physics::Player;
use crate::stream::Persistent;
use crate::testkit::logs;

/// The brutes around the player.
const BRUTES: usize = 6;
/// How far each brute stands from the player, center to center, within its punch's reach.
const RING: f32 = 1.2;
/// The farthest, center to center, at which the game's AI punches: the punch's range of 1 m
/// between the capsule surfaces, and the two capsules' radii.
const REACH: f32 = 1.6;
/// The game's player swings every this many ticks.
const SWING: u64 = 40;

/// What the referee watches: the attacks the game's systems started since it last looked,
/// by attacker and entry, those it found that no game system started, and the errors the
/// game's systems met.
#[derive(Default)]
struct Referee {
    started: Vec<(u64, String)>,
    foreign: Vec<(u64, u64, String)>,
    errors: Vec<String>,
}

/// Starts `attack` for `e` and records it, or the error.
fn swing(world: &mut World, e: Entity, attack: &str) -> bool {
    let Some(id) = world.get::<Persistent>(e).map(|p| p.0) else {
        return false;
    };
    let result = start_attack(world, e, attack, None);
    let mut referee = world.resource_mut::<Referee>();
    match result {
        Ok(()) => referee.started.push((id, attack.to_owned())),
        Err(err) => referee.errors.push(format!("{id}: {attack}: {err}")),
    }
    result.is_ok()
}

/// The game's minimal combat AI: an NPC that sees a hostile entity knows it as an opponent and
/// fights it at once; standing where it is, it punches its first opponent within reach while
/// it holds a slot on it, asking for one in every tick it waits.
fn game_ai(world: &mut World) {
    let mut npcs: Vec<(u64, Entity)> = world
        .query::<(Entity, &Persistent, &Perceived)>()
        .map(|(e, p, _)| (p.0, e))
        .collect();
    npcs.sort_unstable();
    for (id, e) in npcs {
        let seen = world
            .get::<Perceived>(e)
            .map(|p| p.seen.clone())
            .unwrap_or_default();
        for (other, at) in seen {
            if hostile(world, id, other) {
                add_opponent(world, e, other, at);
            }
        }
        let Some(target) = known_opponents(world, e).first().cloned() else {
            continue;
        };
        if combat_state(world, e) != CombatState::Fighting {
            set_combat_state(world, e, CombatState::Fighting);
        }
        let Some(at) = world.get::<Transform>(e).map(|t| t.translation) else {
            continue;
        };
        let near = at.with_y(0.0).distance(target.position.with_y(0.0)) <= REACH;
        if !near || world.has::<Attacking>(e) || !acquire_slot(world, e, target.id) {
            continue;
        }
        if !swing(world, e, "punch") {
            release_slot(world, e);
        }
    }
}

/// The game's player attacks: a bash every [`SWING`] ticks while the player isn't attacking.
fn game_player(world: &mut World) {
    if !world.tick().is_multiple_of(SWING) {
        return;
    }
    let players: Vec<Entity> = world.query::<(Entity, &Player)>().map(|(e, _)| e).collect();
    for e in players {
        if !world.has::<Attacking>(e) {
            swing(world, e, "bash");
        }
    }
}

/// Directly before the attack cues: every attack whose cue hasn't been requested yet, so
/// started since the cues last ran, must be one the game's systems started.
fn referee(world: &mut World) {
    let tick = world.tick();
    let fresh: Vec<(u64, String)> = world
        .query::<(&Persistent, &Attacking)>()
        .filter(|(_, a)| !a.begun)
        .map(|(p, a)| (p.0, a.attack.clone()))
        .collect();
    let mut r = world.resource_mut::<Referee>();
    let started = std::mem::take(&mut r.started);
    for (id, attack) in fresh {
        if !started.contains(&(id, attack.clone())) {
            r.foreign.push((tick, id, attack));
        }
    }
}

/// The engine's systems as a game registers them, then the engine's combat AI and
/// player-attack system removed and the game's own registered.
fn replace(_: &mut World, b: &mut ScheduleBuilder) {
    let (_, engine_actions) = actions();
    register_player_attack(b, engine_actions);
    for name in [
        OPPONENT_TRACKING,
        COMBAT_BEHAVIOR,
        WEAPON_CHOICE,
        PLAYER_ATTACK,
    ] {
        b.remove(name);
    }
    b.add(Phase::Tick, "game_combat_ai", |world, _| game_ai(world))
        .before(ATTACK_CUES)
        .counts_toward(BudgetRow::Ai);
    b.add(Phase::Tick, "game_player_attack", |world, _| {
        game_player(world)
    })
    .before(ATTACK_CUES)
    .counts_toward(BudgetRow::Ai);
    b.add(Phase::Tick, "referee", |world, _| referee(world))
        .before(ATTACK_CUES);
}

/// [`BRUTES`] brutes in a ring around the player, facing it and hostile to it, with the
/// engine's systems replaced as [`replace`] does.
fn ring() -> (Arena, Vec<Entity>) {
    let names: Vec<String> = (0..BRUTES).map(|i| format!("b{i}")).collect();
    let yaw = |i: usize| i as f32 / BRUTES as f32 * 2.0 * PI;
    let entities: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let at = Quat::from_rotation_y(yaw(i)) * Vec3::new(0.0, 0.0, -RING);
            placed_as(name, "brute", at, "")
        })
        .collect();
    let mut a = arena_built(
        "",
        &entities,
        (false, |_: &mut _| {}),
        None,
        CombatSettings::default(),
        |w, b| {
            w.insert_resource(Referee::default());
            replace(w, b);
        },
    );
    let brutes: Vec<Entity> = names.iter().map(|n| a.dummy(n)).collect();
    for (i, &b) in brutes.iter().enumerate() {
        a.arm(b);
        face(&mut a, b, yaw(i) + PI);
    }
    hostility(&mut a, |_, to| to == PLAYER);
    (a, brutes)
}

// req: ENG-CMB-025
#[test]
fn a_game_s_own_minimal_ai_fights_the_player_for_60_s_and_no_engine_system_starts_an_attack() {
    logs::start();
    let (mut a, brutes) = ring();
    let ids: Vec<u64> = brutes.iter().map(|&b| a.id(b)).collect();
    let mut most_slots = 0;
    for tick in 0..60 * 60 {
        a.s.tick();
        let w = &a.s.f.world;
        // Slots: never more than the limit of 2 punch the player at a time.
        let holders = slot_holders(w, PLAYER);
        let punching = brutes.iter().filter(|b| w.has::<Attacking>(**b)).count();
        assert!(holders.len() <= 2, "{holders:?} hold slots at tick {tick}");
        assert!(punching <= 2, "{punching} punch at tick {tick}");
        most_slots = most_slots.max(holders.len());
        // Engagement: each Fighting brute holds combat's reason.
        for &b in &brutes {
            if combat_state(w, b) == CombatState::Fighting {
                let engaged = w.get::<Engaged>(b);
                assert!(
                    engaged.is_some_and(|e| e.reasons.contains(COMBAT_REASON)),
                    "a Fighting brute isn't engaged at tick {tick}"
                );
            }
        }
    }
    let w = &a.s.f.world;
    let referee = w.resource::<Referee>();
    assert!(
        referee.foreign.is_empty(),
        "{} foreign attacks, first {:?}",
        referee.foreign.len(),
        referee.foreign.first()
    );
    assert!(referee.errors.is_empty(), "{:?}", referee.errors);
    assert_eq!(most_slots, 2);
    for &b in &brutes {
        assert_eq!(combat_state(w, b), CombatState::Fighting);
    }
    drop(referee);
    // Hits: every brute got its turn and hit the player, and the player hit the brute in
    // front of it.
    let hits = a.hits();
    for id in &ids {
        assert!(
            hits.iter()
                .any(|h| h.attacker == *id && h.target == super::HitTarget::Entity(PLAYER)),
            "brute {id} never hit the player"
        );
    }
    assert!(
        hits.iter()
            .any(|h| h.attacker == PLAYER && h.target == super::HitTarget::Entity(ids[0])),
        "the player never hit"
    );
    assert!(
        logs::at(Level::Warn).is_empty(),
        "{:?}",
        logs::at(Level::Warn)
    );
    assert!(
        logs::at(Level::Error).is_empty(),
        "{:?}",
        logs::at(Level::Error)
    );
}

// req: ENG-CMB-025
#[test]
fn a_game_can_remove_any_one_of_the_combat_ai_systems() {
    for name in [OPPONENT_TRACKING, COMBAT_BEHAVIOR, WEAPON_CHOICE] {
        let mut a = arena_built(
            "",
            &[],
            (false, |_: &mut _| {}),
            None,
            CombatSettings::default(),
            move |_, b| b.remove(name),
        );
        a.s.ticks(10);
    }
}
