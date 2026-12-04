//! Combat (ENG-CMB): the engine's combat mechanisms, with the rules left to each game. This
//! part holds the combat content and attacks: starting them, their cues and hit windows, what
//! volume and swept attacks hit, projectiles, and area hits.

use std::collections::BTreeSet;
use std::sync::Arc;

use mudwright_core::BudgetRow;
use mudwright_ecs::{Phase, ScheduleBuilder, World};

mod area;
mod attack;
mod defs;
mod projectile;
mod swept;

pub use attack::{
    Attacking, Cooldown, Cooldowns, HitEvent, HitTarget, StartError, Window, cancel_attack,
    start_attack,
};
pub use defs::{
    ATTACK_KIND, AttackDef, AttackInput, BodyPart, CombatDefs, Fighter, HitMode, PROJECTILE_KIND,
    ProjectileDef, Volume, Weapon, attack_kind, band_of, character_fields, check_combat,
    check_fighter, check_weapon, item_fields, projectile_kind,
};
pub use projectile::Projectile;

/// Requests every attack's cue, early in the tick, before locomotion and playback, so a game's
/// request on the same layer at high priority later in the tick, such as a stagger, replaces
/// it. Systems that start attacks for this tick go before it.
pub const ATTACK_CUES: &str = "combat_attack_cues";
/// The hit tests, after physics P6 and the pose and worn systems: projectiles move, hit windows
/// open and close, attacks end and release projectiles, and hit events are sent.
pub const HITS: &str = "combat_hits";

/// The engagement reason combat adds (ENG-CMB, Engagement).
pub const COMBAT_REASON: &str = "combat";

/// Combat's settings, which the game gives at registration.
#[derive(Clone, Debug)]
pub struct CombatSettings {
    /// The body parts of a character whose entry names none; the engine's is one band,
    /// `body`.
    pub body_parts: Vec<BodyPart>,
}

impl Default for CombatSettings {
    fn default() -> Self {
        Self {
            body_parts: vec![BodyPart {
                name: Arc::from("body"),
                from: 0.0,
            }],
        }
    }
}

/// Combat's run-time bookkeeping.
#[derive(Debug, Default)]
pub struct Combat {
    /// The clip sets and cues warned about as lacking a clip event an attack needs.
    warned: BTreeSet<(String, String)>,
    /// The removed attack entries warned about.
    removed: BTreeSet<String>,
    /// The release counter, which orders projectiles; transient, so it restarts after a load.
    released: u64,
}

/// Registers combat's components and events.
pub(crate) fn register_combat_components(world: &mut World) {
    world.register_serial::<Attacking>("attacking");
    world.register_serial::<Cooldowns>("attack_cooldowns");
    world.register_transient::<Projectile>("projectile");
    world.register_event::<HitEvent>("hit");
}

/// Puts combat's resources in the world and registers [`ATTACK_CUES`] and [`HITS`]. Register
/// it with [`crate::register_animation`] and [`crate::register_physics`], whose systems these
/// are ordered against.
pub fn register_combat(
    world: &mut World,
    schedule: &mut ScheduleBuilder,
    settings: CombatSettings,
) {
    world.insert_resource(settings);
    world.insert_resource(Combat::default());
    schedule
        .add(Phase::Tick, ATTACK_CUES, |world, _| {
            attack::attack_cues(world)
        })
        .before(crate::animation::LOCOMOTION)
        .counts_toward(BudgetRow::Ai);
    schedule
        .add(Phase::Tick, HITS, attack::hits)
        .after(crate::animation::WORN)
        .counts_toward(BudgetRow::Ai);
}
