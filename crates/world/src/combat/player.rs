//! The player-attack system (ENG-CMB, Player attacks): the player's attack and alternate
//! attack, aiming, and drawing or stowing the weapon, by bindings, with one buffered press. It
//! uses only the Rust API's operations, so a game can remove it and register its own.

use std::sync::Arc;

use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Context, Entity, Phase, ScheduleBuilder, World};
use mudwright_physics::{Layer as BodyLayer, LayerMask, QueryFilter};
use mudwright_platform::ActionId;

use super::attack::{Attacking, available, start_attack};
use super::defs::{AttackInput, HitMode, Weapon};
use crate::define::CHARACTER_KIND;
use crate::entity_logic::with_streaming;
use crate::physics::{Physics, Player, TickInput};
use crate::stream::{Persistent, Streaming};

/// The engine's player-attack system, which a game may remove and replace (ENG-CMB-025).
pub const PLAYER_ATTACK: &str = "combat_player_attack";

/// How far along the camera ray the aim point lies when the ray hits nothing, in meters.
pub const AIM_DISTANCE: f32 = 500.0;

/// The actions the player-attack system reads, all buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackActions {
    /// Starts the matching attack whose input is `primary`.
    pub attack: ActionId,
    /// Starts the matching attack whose input is `alternate`.
    pub attack_alt: ActionId,
    /// Aims while held.
    pub aim: ActionId,
    /// Each press draws the weapon, or stows it.
    pub draw: ActionId,
}

/// The camera the player aims with, which the game's camera sets for each tick: a ray from
/// its position along its -Z axis passes through the screen center.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AimCamera {
    /// Its position, in region space.
    pub position: Vec3,
    /// Its orientation; it looks down its local -Z axis.
    pub rotation: Quat,
}

/// Registers the engine's player-attack system, [`PLAYER_ATTACK`], before
/// [`super::ATTACK_CUES`], so an attack it starts plays in the tick. Register it with
/// [`super::register_combat`].
pub fn register_player_attack(schedule: &mut ScheduleBuilder, actions: AttackActions) {
    // Each player's buffered input: the last attack input pressed during an attack.
    let mut buffered: Vec<(Entity, AttackInput)> = Vec::new();
    let system = move |world: &mut World, _: &mut Context<'_>| {
        let Some(pressed) = read(world, &actions) else {
            return 0;
        };
        let players: Vec<Entity> = world.query::<(Entity, &Player)>().map(|(e, _)| e).collect();
        buffered.retain(|(e, _)| players.contains(e));
        for e in players {
            let mut buffer = buffered
                .iter()
                .position(|(b, _)| *b == e)
                .map(|i| buffered.swap_remove(i).1);
            play(world, e, pressed, &mut buffer);
            if let Some(input) = buffer {
                buffered.push((e, input));
            }
        }
        0
    };
    schedule
        .add(
            Phase::Tick,
            PLAYER_ATTACK,
            super::timed(|t| &mut t.hits, system),
        )
        .before(super::ATTACK_CUES)
        .counts_toward(BudgetRow::Ai);
}

/// What the tick's input asks of the player-attack system.
#[derive(Debug, Clone, Copy)]
struct Pressed {
    /// The attack input pressed in the tick; `primary` if both were.
    input: Option<AttackInput>,
    aim: bool,
    draw: bool,
}

fn read(world: &World, actions: &AttackActions) -> Option<Pressed> {
    let input = world.try_resource::<TickInput>()?;
    let input = &input.0;
    let primary = input.button(actions.attack).presses > 0;
    let alternate = input.button(actions.attack_alt).presses > 0;
    Some(Pressed {
        input: if primary {
            Some(AttackInput::Primary)
        } else {
            alternate.then_some(AttackInput::Alternate)
        },
        aim: input.button(actions.aim).down,
        draw: input.button(actions.draw).presses % 2 == 1,
    })
}

/// One player's tick. During an attack, a press only fills the buffer, which holds the last
/// input pressed. Otherwise draw toggles the weapon, and the press of the tick, or else the
/// buffered one, starts its matching attack; with a weapon stowed and nothing wielded, it
/// draws the weapon instead. A buffered input that can't start is discarded.
fn play(world: &mut World, e: Entity, pressed: Pressed, buffer: &mut Option<AttackInput>) {
    if world.has::<Attacking>(e) {
        if pressed.input.is_some() {
            *buffer = pressed.input;
        }
        return;
    }
    let Some(id) = world.get::<Persistent>(e).map(|p| p.0) else {
        return;
    };
    if pressed.draw {
        toggle_weapon(world, id);
    }
    let Some(wanted) = pressed.input.or(buffer.take()) else {
        return;
    };
    *buffer = None;
    let Some(choice) = world
        .try_resource::<Streaming>()
        .map(|s| choose(world, &s, id, wanted))
    else {
        return;
    };
    let attack = match choice {
        Choice::Draw(item) => {
            with_streaming(world, |w, s| {
                if let Err(err) = s.wield(w, item) {
                    log::warn!("{err}");
                }
            });
            return;
        }
        Choice::Attack(attack, mode) => (attack, mode),
        Choice::Nothing => return,
    };
    let aim = (pressed.aim && attack.1 == HitMode::Projectile)
        .then(|| aim_point(world, e))
        .flatten();
    // An attack on cooldown doesn't start; neither the press nor the buffer waits for it.
    let _ = start_attack(world, e, &attack.0, aim);
}

/// What an attack input does.
enum Choice {
    /// It starts this attack, of this hit mode.
    Attack(Arc<str>, HitMode),
    /// It draws this stowed weapon.
    Draw(u64),
    /// Nothing: no attack matches it, or none that matches is available.
    Nothing,
}

/// The first available attack matching `input` of the wielded weapon, or of the player's
/// character entry when nothing is wielded; or, with nothing wielded and a weapon stowed, the
/// weapon to draw first.
fn choose(world: &World, s: &Streaming, id: u64, input: AttackInput) -> Choice {
    let combat = s.definitions().combat();
    let weapons = weapons(world, s, id);
    let attacks = match weapons.iter().find(|(_, _, wielded)| *wielded) {
        Some((_, weapon, _)) => weapon.attacks.clone(),
        None => {
            if let Some((item, _, _)) = weapons.first() {
                return Choice::Draw(*item);
            }
            let entry = s.definitions().player().map(str::to_owned).or_else(|| {
                s.entry_of(id)
                    .filter(|e| e.kind == CHARACTER_KIND)
                    .map(|e| e.id)
            });
            entry
                .and_then(|e| combat.fighter(&e).map(|f| f.attacks.clone()))
                .unwrap_or_default()
        }
    };
    attacks
        .iter()
        .filter_map(|a| combat.attack(a))
        .find(|def| def.input == Some(input) && available(s, id, def))
        .map_or(Choice::Nothing, |def| {
            Choice::Attack(def.id.clone(), def.hit_mode)
        })
}

/// The player's equipped weapons that can be wielded and allow attacks, in carried order, and
/// whether each is wielded.
fn weapons(world: &World, s: &Streaming, id: u64) -> Vec<(u64, Arc<Weapon>, bool)> {
    let combat = s.definitions().combat();
    s.carried_items(id)
        .into_iter()
        .filter(|&i| s.wielded_socket(world, i).is_some())
        .filter_map(|i| {
            let weapon = combat.weapon(&s.item_entry(i)?)?.clone();
            (!weapon.attacks.is_empty()).then(|| (i, weapon, s.is_wielded(world, i)))
        })
        .collect()
}

/// Stows the player's wielded weapons, or, with none wielded, draws the first.
fn toggle_weapon(world: &mut World, id: u64) {
    with_streaming(world, |w, s| {
        let weapons = weapons(w, s, id);
        let wielded: Vec<u64> = weapons
            .iter()
            .filter(|(_, _, wielded)| *wielded)
            .map(|(item, _, _)| *item)
            .collect();
        if wielded.is_empty() {
            if let Some((item, _, _)) = weapons.first()
                && let Err(err) = s.wield(w, *item)
            {
                log::warn!("{err}");
            }
        } else {
            for item in wielded {
                s.stow(w, item);
            }
        }
    });
}

/// Where a ray from the aim camera through the screen center first hits a character, loose
/// object, or the world layer, ignoring the player's own capsule; or the point
/// [`AIM_DISTANCE`] along it. `None` without an aim camera.
fn aim_point(world: &World, player: Entity) -> Option<Vec3> {
    let camera = *world.try_resource::<AimCamera>()?;
    let direction = (camera.rotation * Vec3::NEG_Z).try_normalize()?;
    let exclude = [player.to_bits()];
    let filter = QueryFilter {
        layers: LayerMask::of(&[
            BodyLayer::CHARACTER,
            BodyLayer::LOOSE_OBJECT,
            BodyLayer::WORLD,
        ]),
        exclude: &exclude,
    };
    let distance = world.try_resource::<Physics>().and_then(|p| {
        p.world
            .cast_ray(camera.position, direction, AIM_DISTANCE, filter)
            .map(|hit| hit.distance)
    });
    Some(camera.position + direction * distance.unwrap_or(AIM_DISTANCE))
}

#[cfg(test)]
#[path = "player_tests.rs"]
pub(super) mod tests;
