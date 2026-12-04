//! Combat behavior (ENG-CMB, Combat AI): what a Fighting NPC does in every tick. It chooses its
//! opponent, moves, attacks, and flees; weapon choice is a system of its own.

use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::MovementIntent;

use super::attack::{Attacking, Cooldowns, available, capsule_center, start_attack, tick_length};
use super::defs::{AttackDef, HitMode};
use super::perception::{PairFn, live, perceivers};
use super::slots::{acquire_slot, prune, release_slot, slot_open};
use super::tracking::{CombatState, KnownOpponent, combat_state, known_opponents, style_of};
use crate::animation::{LookAt, LookTarget};
use crate::define::CHARACTER_KIND;
use crate::physics::{NavTarget, Physics};
use crate::random::SimRandom;
use crate::stream::Streaming;

/// How much nearer than its opponent another known opponent must be before a Fighting NPC
/// changes to it, in meters (ENG-CMB, Combat AI).
pub const OPPONENT_MARGIN: f32 = 2.0;
/// How fast combat AI turns an NPC toward where it faces, in radians per second.
const TURN_RATE: f32 = std::f32::consts::TAU;
/// How far a navigation target may lie from where it should before combat AI moves it, in
/// meters; a new target makes the crowd plan a path again.
const RETARGET: f32 = 0.5;
/// How near a distance an NPC must be to keep it, in meters.
const KEEP: f32 = 0.5;
/// How far around its opponent a circling NPC's next navigation target lies, in radians.
const CIRCLE_STEP: f32 = 0.6;
/// How far ahead of a fleeing NPC its navigation target lies, in meters.
const FLEE_AHEAD: f32 = 8.0;

/// The game's flee check: whether an NPC (the first) flees its opponent (the second)
/// (ENG-CMB, Combat AI). Without one, NPCs never flee.
pub struct FleeCheck(pub Box<PairFn>);

/// The game's opponent score of an NPC (the first) for a known opponent (the second), which
/// replaces the distance in choosing its opponent: the lowest wins, by the opponent margin.
pub struct OpponentScore(pub Box<ScoreFn>);

/// A function of the world and two entities, by persistent ID, that gives a number.
pub type ScoreFn = dyn Fn(&World, u64, u64) -> f32;

/// What combat behavior keeps on a Fighting NPC; transient, chosen again after a load.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fight {
    /// Its opponent, by persistent ID.
    pub opponent: u64,
    /// The navigation target combat set, if any.
    steering: Option<Vec3>,
}

/// A Fighting NPC's opponent, by persistent ID (ENG-CMB, Combat AI).
pub fn opponent(world: &World, npc: Entity) -> Option<u64> {
    world.get::<Fight>(npc).map(|f| f.opponent)
}

/// The chance that an NPC whose attack fits starts one in a tick of `tick` seconds: the one
/// that gives `aggression` per second.
pub(super) fn start_chance(aggression: f32, tick: f32) -> f64 {
    let a = f64::from(aggression.clamp(0.0, 1.0));
    1.0 - (1.0 - a).powf(f64::from(tick))
}

/// Draws whether to start an attack, and if so, which of `weights`.
pub(super) fn draw(rng: &mut SimRandom, chance: f64, weights: &[f32]) -> Option<usize> {
    if rng.unit() >= chance {
        return None;
    }
    rng.pick(weights)
}

/// Every attack needs a slot but a projectile attack (ENG-CMB, Combat AI).
fn needs_slot(a: &AttackDef) -> bool {
    a.hit_mode != HitMode::Projectile
}

/// Whether an attack's distance range holds `d`.
fn fits(a: &AttackDef, d: f32) -> bool {
    (a.range.0..=a.range.1).contains(&d)
}

/// A capsule's radius, 0 for an entity without one.
fn radius(physics: &Physics, e: Entity) -> f32 {
    physics
        .capsule(e)
        .and_then(|b| physics.world.capsule_size(b))
        .map_or(0.0, |(r, _)| r)
}

/// The available attacks of an NPC: those of its wielded weapon, then its character entry's.
fn attacks_of(world: &World, s: &Streaming, id: u64) -> Vec<Arc<AttackDef>> {
    let combat = s.definitions().combat();
    let weapon = s.carried_items(id).into_iter().find_map(|item| {
        let w = combat.weapon(&s.item_entry(item)?)?;
        s.is_wielded(world, item).then(|| w.attacks.clone())
    });
    let own = s
        .entry_of(id)
        .filter(|e| e.kind == CHARACTER_KIND)
        .and_then(|e| combat.fighter(&e.id).map(|f| f.attacks.clone()));
    let mut out: Vec<Arc<AttackDef>> = Vec::new();
    for a in weapon.into_iter().chain(own).flatten() {
        if let Some(def) = combat.attack(&a)
            && !out.iter().any(|o| o.id == def.id)
            && available(s, id, def)
        {
            out.push(def.clone());
        }
    }
    out
}

/// Where an NPC goes.
enum Goal {
    /// It stays where it is.
    Stand,
    /// It comes to this distance from its opponent, between capsule surfaces, and stays
    /// within the tolerance (the second) of it.
    Distance(f32, f32),
    /// It keeps this distance and circles its opponent, counterclockwise seen from above for
    /// a positive sign.
    Circle(f32, f32),
    /// It moves away from its opponent.
    Flee,
}

/// Runs combat behavior for each fully simulated NPC that isn't inert, in persistent ID order:
/// a Fighting NPC fights, and one that stopped fighting gives back its movement.
pub(super) fn behave(world: &mut World) {
    prune(world);
    let npcs = perceivers(world);
    let stale: Vec<Entity> = world
        .query::<(Entity, &Fight)>()
        .map(|(e, _)| e)
        .filter(|e| !npcs.iter().any(|(_, n)| n == e))
        .collect();
    for e in stale {
        stop(world, e);
    }
    for (id, e) in npcs {
        if combat_state(world, e) == CombatState::Fighting {
            fight(world, id, e);
        } else if world.has::<Fight>(e) {
            stop(world, e);
        }
    }
}

/// Gives back what fighting took: combat's navigation target, look-at, and turn, its place in
/// the lines for attack slots, and the intent's velocity.
fn stop(world: &mut World, e: Entity) {
    let Some(f) = world.remove::<Fight>(e) else {
        return;
    };
    release_slot(world, e);
    if f.steering.is_some() {
        world.remove::<NavTarget>(e);
    }
    if let Some(mut i) = world.get_mut::<MovementIntent>(e) {
        i.velocity = Vec3::ZERO;
        i.turn = 0.0;
    }
    let target = live(world, f.opponent).map(LookTarget::Entity);
    if let Some(mut l) = world.get_mut::<LookAt>(e)
        && l.target == target
    {
        l.target = None;
    }
}

/// An opponent's position as the NPC knows it, its live entity, and its capsule's radius.
struct Foe {
    id: u64,
    at: Vec3,
    e: Option<Entity>,
    radius: f32,
}

/// The NPC's opponent: the known opponent with the lowest score, its distance or the game's,
/// kept until another's is lower by the margin.
fn choose(
    world: &World,
    (id, e): (u64, Entity),
    at: Vec3,
    kept: Option<u64>,
) -> Option<(u64, Vec3)> {
    let known = known_opponents(world, e);
    let game = world.try_resource::<OpponentScore>();
    let score = |o: &KnownOpponent| match &game {
        Some(f) => (f.0)(world, id, o.id),
        None => (o.position - at).with_y(0.0).length(),
    };
    let best = known
        .iter()
        .map(|o| (score(o), o))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)))?;
    let kept = known
        .iter()
        .find(|o| Some(o.id) == kept)
        .filter(|o| score(o) - best.0 < OPPONENT_MARGIN);
    kept.or(Some(best.1)).map(|o| (o.id, o.position))
}

/// One Fighting NPC's tick: its opponent, its attack, its movement, and where it faces.
fn fight(world: &mut World, id: u64, e: Entity) {
    let Some(at) = world.get::<Transform>(e).map(|t| t.translation) else {
        return;
    };
    let kept = world.get::<Fight>(e).map(|f| f.opponent);
    let Some((opponent, seen_at)) = choose(world, (id, e), at, kept) else {
        stop(world, e);
        return;
    };
    let fe = live(world, opponent);
    let (mine, theirs) = world.try_resource::<Physics>().map_or((0.0, 0.0), |p| {
        (radius(&p, e), fe.map_or(0.0, |x| radius(&p, x)))
    });
    let foe = Foe {
        id: opponent,
        at: seen_at,
        e: fe,
        radius: theirs,
    };
    let d = ((foe.at - at).with_y(0.0).length() - mine - foe.radius).max(0.0);
    let style = style_of(world, e);
    let flees = world
        .try_resource::<FleeCheck>()
        .is_some_and(|f| (f.0)(world, id, opponent));
    let attacks = world
        .try_resource::<Streaming>()
        .map(|s| attacks_of(world, &s, id))
        .unwrap_or_default();
    let melee = attacks.iter().any(|a| needs_slot(a));
    // An attacker keeps its slot until its attack ends; one that doesn't want one leaves the
    // lines.
    let open = if world.has::<Attacking>(e) {
        false
    } else if flees || !melee {
        release_slot(world, e);
        false
    } else {
        slot_open(world, e, opponent)
    };
    let cooling = world
        .get::<Cooldowns>(e)
        .map(|c| c.clone())
        .unwrap_or_default();
    let usable: Vec<&Arc<AttackDef>> = attacks
        .iter()
        .filter(|a| !cooling.left.iter().any(|c| *c.attack == *a.id))
        .filter(|a| open || !needs_slot(a))
        .collect();
    let fitting: Vec<&Arc<AttackDef>> = usable.iter().copied().filter(|a| fits(a, d)).collect();
    if !flees && !world.has::<Attacking>(e) && !fitting.is_empty() {
        attack(world, e, &foe, &fitting, style.aggression);
    }
    let goal = if flees {
        Goal::Flee
    } else if world.has::<Attacking>(e) || !fitting.is_empty() {
        Goal::Stand
    } else if let Some(wanted) = nearest_range(&usable, d) {
        Goal::Distance(wanted, 0.0)
    } else if melee && !open {
        Goal::Circle(
            style.preferred_distance,
            if id.is_multiple_of(2) { 1.0 } else { -1.0 },
        )
    } else {
        Goal::Distance(style.preferred_distance, KEEP)
    };
    let previous = world.get::<Fight>(e).and_then(|f| f.steering);
    let steering = steer(world, e, at, &foe, mine + foe.radius, goal, previous);
    face(world, e, at, &foe, steering.filter(|_| flees));
    if let Some(fe) = foe.e {
        look_at(world, e, LookTarget::Entity(fe));
    }
    let f = Fight { opponent, steering };
    if world.get::<Fight>(e).is_none_or(|old| *old != f) {
        world.insert(e, f);
    }
}

/// Draws whether to start one of `fitting` and which, and starts it, taking a slot for one
/// that needs it and aiming a projectile attack at the opponent's capsule center.
fn attack(world: &mut World, e: Entity, foe: &Foe, fitting: &[&Arc<AttackDef>], aggression: f32) {
    let chance = start_chance(aggression, tick_length(world));
    let weights: Vec<f32> = fitting.iter().map(|a| a.weight).collect();
    let chosen = world
        .try_resource_mut::<SimRandom>()
        .and_then(|mut rng| draw(&mut rng, chance, &weights));
    let Some(a) = chosen.and_then(|i| fitting.get(i)) else {
        return;
    };
    if needs_slot(a) && !acquire_slot(world, e, foe.id) {
        return;
    }
    let aim = (a.hit_mode == HitMode::Projectile).then(|| {
        let physics = world.try_resource::<Physics>();
        let t = foe.e.and_then(|x| world.get::<Transform>(x).map(|t| *t));
        match (physics, foe.e.zip(t)) {
            (Some(p), Some((x, t))) => capsule_center(&p, x, &t),
            _ => foe.at + Vec3::Y * 0.9,
        }
    });
    if start_attack(world, e, &a.id, aim).is_err() {
        release_slot(world, e);
    }
}

/// The distance to come to for the usable attack whose range lies nearest `d`, a little
/// inside it; `None` without usable attacks.
fn nearest_range(usable: &[&Arc<AttackDef>], d: f32) -> Option<f32> {
    usable
        .iter()
        .map(|a| {
            let (lo, hi) = a.range;
            let inside = (KEEP * 0.5).min((hi - lo) * 0.5);
            let to = if d < lo { lo + inside } else { hi - inside };
            ((to - d).abs(), to)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, to)| to)
}

/// Sets or keeps combat's navigation target for `goal`, `radii` the two capsules' radii added,
/// and stops the NPC where it stands; returns the target.
fn steer(
    world: &mut World,
    e: Entity,
    at: Vec3,
    foe: &Foe,
    radii: f32,
    goal: Goal,
    previous: Option<Vec3>,
) -> Option<Vec3> {
    let out = (at - foe.at).with_y(0.0);
    let out_dir = out.try_normalize().unwrap_or(Vec3::Z);
    let center = |d: f32| d + radii;
    let ring = |p: Vec3, d: f32| ((p - foe.at).with_y(0.0).length() - center(d)).abs() <= KEEP;
    let target = match goal {
        Goal::Stand => None,
        Goal::Distance(d, tolerance) => {
            let wanted = foe.at.with_y(at.y) + out_dir * center(d);
            let here = (out.length() - center(d)).abs() <= tolerance;
            match previous {
                Some(p) if p.distance(wanted) <= RETARGET => Some(p),
                _ if here => None,
                _ => Some(wanted),
            }
        }
        Goal::Circle(d, sign) => {
            let kept =
                previous.filter(|p| ring(*p, d) && p.with_y(0.0).distance(at.with_y(0.0)) > KEEP);
            if !ring(at, d) {
                let wanted = foe.at.with_y(at.y) + out_dir * center(d);
                previous
                    .filter(|p| p.distance(wanted) <= RETARGET)
                    .or(Some(wanted))
            } else {
                kept.or_else(|| {
                    let step = Quat::from_rotation_y(CIRCLE_STEP * sign);
                    Some(foe.at.with_y(at.y) + step * out_dir * center(d))
                })
            }
        }
        Goal::Flee => {
            let ahead = |p: Vec3| {
                p.with_y(0.0).distance(at.with_y(0.0)) > 2.0
                    && (p - foe.at).with_y(0.0).length() > out.length()
            };
            previous
                .filter(|p| ahead(*p))
                .or(Some(at + out_dir * FLEE_AHEAD))
        }
    };
    match target {
        Some(p) if previous != Some(p) || !world.has::<NavTarget>(e) => {
            world.insert(e, NavTarget(p));
        }
        None if previous.is_some() => {
            world.remove::<NavTarget>(e);
        }
        _ => {}
    }
    if target.is_none() {
        match world.get_mut::<MovementIntent>(e) {
            Some(mut i) if i.velocity != Vec3::ZERO => i.velocity = Vec3::ZERO,
            _ => {}
        }
    }
    target
}

/// Turns the NPC toward its opponent, or away from it toward `fleeing`, at most at the turn
/// rate.
fn face(world: &mut World, e: Entity, at: Vec3, foe: &Foe, fleeing: Option<Vec3>) {
    let Some(facing) = world.get::<Transform>(e).map(|t| t.rotation) else {
        return;
    };
    let toward = fleeing.map_or(foe.at - at, |p| p - at);
    let forward = (facing * Vec3::NEG_Z).with_y(0.0);
    let turn = match (forward.try_normalize(), toward.with_y(0.0).try_normalize()) {
        (Some(f), Some(w)) => {
            let angle = f32::atan2(f.cross(w).y, f.dot(w));
            let max = TURN_RATE * tick_length(world);
            angle.clamp(-max, max)
        }
        _ => 0.0,
    };
    let had = world
        .get_mut::<MovementIntent>(e)
        .map(|mut i| {
            if i.turn != turn {
                i.turn = turn;
            }
        })
        .is_some();
    if !had {
        let intent = MovementIntent {
            turn,
            ..MovementIntent::default()
        };
        world.insert(e, intent);
    }
}

/// Sets the NPC's look-at target, which code sets, to `target`.
fn look_at(world: &mut World, e: Entity, target: LookTarget) {
    let had = world
        .get_mut::<LookAt>(e)
        .map(|mut l| {
            if l.target != Some(target) {
                l.target = Some(target);
            }
        })
        .is_some();
    if !had {
        world.insert(e, LookAt::at(target));
    }
}

#[cfg(test)]
#[path = "behavior_tests.rs"]
mod tests;
