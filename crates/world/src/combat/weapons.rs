//! Weapon choice (ENG-CMB, Combat AI, step 2): a Fighting NPC wields an equipped weapon whose
//! attack fits the distance to its opponent, switches to another once none of the wielded
//! weapon's attacks has fit for its weapon switch time, and stows its weapon on returning to
//! Calm.

use std::sync::Arc;

use mudwright_ecs::{Entity, Transform, World};

use super::attack::available;
use super::behavior::{choose, opponent, radii};
use super::defs::Weapon;
use super::perception::{live, perceivers};
use super::tracking::{CombatState, Combatant, change, style_of, ticks_of};
use crate::entity_logic::with_streaming;
use crate::npc::Inert;
use crate::stream::{Persistent, Streaming};

/// An equipped weapon that can be wielded.
struct Held {
    /// Its persistent ID.
    id: u64,
    weapon: Arc<Weapon>,
    wielded: bool,
}

/// An NPC's equipped weapons whose slot has a wielded socket, in persistent ID order.
fn equipped(world: &World, s: &Streaming, npc: u64) -> Vec<Held> {
    let combat = s.definitions().combat();
    s.carried_items(npc)
        .into_iter()
        .filter(|&i| s.wielded_socket(world, i).is_some())
        .filter_map(|i| {
            let weapon = combat.weapon(&s.item_entry(i)?)?.clone();
            Some(Held {
                id: i,
                weapon,
                wielded: s.is_wielded(world, i),
            })
        })
        .collect()
}

/// Whether an available attack of `weapon` fits the distance `d`, between capsule surfaces.
fn fits(s: &Streaming, npc: u64, weapon: &Weapon, d: f32) -> bool {
    let combat = s.definitions().combat();
    weapon
        .attacks
        .iter()
        .filter_map(|a| combat.attack(a))
        .any(|def| available(s, npc, def) && (def.range.0..=def.range.1).contains(&d))
}

/// Runs weapon choice: armed NPCs that are Calm again stow their weapons, in persistent ID
/// order, and then each fully simulated Fighting NPC that isn't inert chooses its weapon.
/// Returns how many NPCs it ran for.
pub(super) fn choose_weapons(world: &mut World) -> usize {
    let mut calm: Vec<(u64, Entity)> = world
        .query::<(Entity, &Persistent, &Combatant)>()
        .filter(|(e, _, c)| c.armed && c.state() == CombatState::Calm && !world.has::<Inert>(*e))
        .map(|(e, p, _)| (p.0, e))
        .collect();
    calm.sort_unstable();
    for (id, e) in calm {
        let wielded = wielded(world, id);
        with_streaming(world, |w, s| {
            for item in wielded {
                s.stow(w, item);
            }
        });
        change(world, e, |c| c.armed = false);
    }
    let npcs = perceivers(world);
    let ran = npcs.len();
    for (id, e) in npcs {
        let state = world.get::<Combatant>(e).map(|c| (c.state(), c.switch));
        match state {
            Some((CombatState::Fighting, _)) => arm(world, id, e),
            // Entering Fighting again chooses at once.
            Some((CombatState::Alerted | CombatState::Searching, switch)) if switch > 0 => {
                change(world, e, |c| c.switch = 0);
            }
            _ => {}
        }
    }
    ran
}

/// The equipped weapons an NPC wields.
fn wielded(world: &World, npc: u64) -> Vec<u64> {
    world
        .try_resource::<Streaming>()
        .map_or_else(Vec::new, |s| {
            equipped(world, &s, npc)
                .into_iter()
                .filter(|h| h.wielded)
                .map(|h| h.id)
                .collect()
        })
}

/// The distance between the capsule surfaces of a Fighting NPC and its opponent, as it knows
/// the opponent's position.
fn distance(world: &World, id: u64, e: Entity) -> Option<f32> {
    let at = world.get::<Transform>(e)?.translation;
    let (foe, seen) = choose(world, (id, e), at, opponent(world, e))?;
    let (mine, theirs) = radii(world, e, live(world, foe));
    Some(((seen - at).with_y(0.0).length() - mine - theirs).max(0.0))
}

/// One Fighting NPC's weapon choice. On entering Fighting, it wields the equipped weapon with an
/// attack that fits, preferring the one it wields, or else keeps the one it wields or wields
/// its first; later, once its weapon switch time has passed without a fit, or at once with
/// nothing wielded, the first other equipped weapon with an attack that fits.
fn arm(world: &mut World, id: u64, e: Entity) {
    let Some(c) = world.get::<Combatant>(e).map(|c| c.clone()) else {
        return;
    };
    let Some(d) = distance(world, id, e) else {
        return;
    };
    let full = ticks_of(world)(style_of(world, e).weapon_switch_time);
    let Some((wield, switch)) = world.try_resource::<Streaming>().map(|s| {
        let held = equipped(world, &s, id);
        let fitting = |h: &&Held| fits(&s, id, &h.weapon, d);
        let wielded = held.iter().find(|h| h.wielded);
        if !c.armed {
            let pick = wielded
                .filter(fitting)
                .or_else(|| held.iter().find(fitting))
                .or(wielded)
                .or(held.first());
            let switch = if pick.is_some() { full } else { 0 };
            return (pick.filter(|h| !h.wielded).map(|h| h.id), switch);
        }
        let other = held.iter().filter(|h| !h.wielded).find(fitting);
        match wielded {
            Some(h) if fitting(&h) => (None, full),
            Some(_) => match c.switch.saturating_sub(1) {
                0 => (other.map(|o| o.id), if other.is_some() { full } else { 0 }),
                left => (None, left),
            },
            // With nothing in hand, it draws a weapon that fits at once.
            None => (other.map(|o| o.id), if other.is_some() { full } else { 0 }),
        }
    }) else {
        return;
    };
    if let Some(item) = wield {
        let before = wielded(world, id);
        with_streaming(world, |w, s| {
            for old in before {
                s.stow(w, old);
            }
            if let Err(err) = s.wield(w, item) {
                log::warn!("{err}");
            }
        });
    }
    change(world, e, |c| {
        c.armed = true;
        c.switch = switch;
    });
}

#[cfg(test)]
#[path = "weapons_tests.rs"]
mod tests;
