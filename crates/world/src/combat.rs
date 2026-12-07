//! Combat (ENG-CMB): the engine's combat mechanisms, with the rules left to each game. This
//! part holds the combat content and attacks: starting them, their cues and hit windows, what
//! volume and swept attacks hit, projectiles, and area hits; hostility, perception, and
//! opponent tracking; combat behavior with its attack slots; weapon choice; knockback; the
//! player-attack system; and the grid of reduced NPCs that hit tests test, with the engagement
//! a hit on one gives it.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_core::BudgetRow;
use mudwright_ecs::{Context, Phase, ScheduleBuilder, World};

mod area;
mod attack;
mod behavior;
mod defs;
mod knockback;
mod logic;
mod perception;
mod player;
mod projectile;
mod reduced;
mod slots;
mod swept;
mod tracking;
mod weapons;

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod fight_tests;
#[cfg(test)]
mod music_tests;
#[cfg(test)]
mod reload_tests;
#[cfg(test)]
mod replace_tests;
#[cfg(test)]
mod save_tests;

pub use attack::{
    Attacking, Cooldown, Cooldowns, HitEvent, HitTarget, StartError, Window, cancel_attack,
    start_attack,
};
pub use behavior::{Fight, FleeCheck, OPPONENT_MARGIN, OpponentScore, ScoreFn, opponent};
pub use defs::{
    ATTACK_KIND, AttackDef, AttackInput, BodyPart, COMBAT_STYLE_KIND, CombatDefs, CombatStyle,
    Fighter, HitMode, PROJECTILE_KIND, ProjectileDef, Volume, Weapon, attack_kind, band_of,
    character_fields, check_combat, check_fighter, check_weapon, combat_style_kind, item_fields,
    projectile_kind,
};
pub use knockback::{KNOCKBACK_HOLD, KNOCKBACK_TIME, Knockback, knockback, knockback_away};
pub use logic::register_combat_logic;
pub use perception::{
    EYE_HEIGHT, HostilityCheck, NoiseEvent, PairFn, Perceived, SIGHT_INTERVAL, SightCheck, hostile,
    send_noise,
};
pub use player::{AIM_DISTANCE, AimCamera, AttackActions, PLAYER_ATTACK, register_player_attack};
pub use projectile::Projectile;
pub use reduced::{GRID_CELL, STRUCK_TIME};
pub use slots::{AttackSlots, acquire_slot, release_slot, slot_holders};
pub use tracking::{
    CombatState, Combatant, KnownOpponent, add_opponent, calm, combat_state, known_opponents,
    remove_opponent, set_combat_state,
};
pub(crate) use tracking::{holds_routine, holds_stored, release, restore};

/// Requests every attack's cue, early in the tick, before locomotion and playback, so a game's
/// request on the same layer at high priority later in the tick, such as a stagger, replaces
/// it. Systems that start attacks for this tick go before it.
pub const ATTACK_CUES: &str = "combat_attack_cues";
/// The hit tests, after physics P6 and the pose and worn systems: projectiles move, hit windows
/// open and close, attacks end and release projectiles, and hit events are sent.
pub const HITS: &str = "combat_hits";

/// Perception, after the hit tests: what each fully simulated NPC sees, hears, and was hit by.
pub const PERCEPTION: &str = "combat_perception";
/// Opponent tracking, after perception: known opponents and combat states.
pub const OPPONENT_TRACKING: &str = "combat_opponent_tracking";
/// Combat behavior, before [`ATTACK_CUES`], so an attack it starts plays in the tick: each
/// Fighting NPC's opponent, movement, and attack, a reacting NPC's turn toward its opponent,
/// and an Alerted or Searching NPC's search, with what opponent tracking gave in the last
/// tick.
pub const COMBAT_BEHAVIOR: &str = "combat_behavior";
/// Weapon choice, before [`COMBAT_BEHAVIOR`], so a Fighting NPC attacks with the weapon it
/// chose: the weapon each Fighting NPC wields, and stowing it on returning to Calm.
pub const WEAPON_CHOICE: &str = "combat_weapon_choice";
/// Knockback, directly before physics P1: each knocked-back character's external velocity
/// for the tick.
pub const KNOCKBACK: &str = "combat_knockback";

/// The engagement reason combat adds (ENG-CMB, Engagement).
pub const COMBAT_REASON: &str = "combat";

/// Combat's settings, which the game gives at registration.
#[derive(Clone, Debug)]
pub struct CombatSettings {
    /// The body parts of a character whose entry names none; the engine's is one band,
    /// `body`.
    pub body_parts: Vec<BodyPart>,
    /// The combat style of a character whose entry names none.
    pub style: CombatStyle,
    /// The sight distance of a character whose entry sets none, in meters.
    pub sight_distance: f32,
    /// The view cone of a character whose entry sets none, in degrees.
    pub view_cone: f32,
    /// The attack slot limit: how many attackers make melee attacks on one target at a time.
    pub slot_limit: usize,
}

impl Default for CombatSettings {
    fn default() -> Self {
        Self {
            body_parts: vec![BodyPart {
                name: Arc::from("body"),
                from: 0.0,
            }],
            style: CombatStyle::default(),
            sight_distance: 40.0,
            view_cone: 120.0,
            slot_limit: 2,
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
    /// The time combat's systems took since the last [`Combat::take_times`].
    times: CombatTimes,
}

impl Combat {
    /// The time each part of combat's budget took since the last call, which resets them.
    pub fn take_times(&mut self) -> CombatTimes {
        std::mem::take(&mut self.times)
    }
}

/// The time combat's systems took, by part of its budget table (ENG-CMB, Budget), and the
/// NPCs perception and the combat AI systems ran for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CombatTimes {
    /// Perception: sight checks and noise.
    pub perception: Duration,
    /// Combat AI: opponent tracking, weapon choice, and combat behavior.
    pub ai: Duration,
    /// Hit tests, projectiles, area hits, and the player-attack system, with attack cues and
    /// knockback.
    pub hits: Duration,
    /// How many NPCs perception and the combat AI systems ran for, each system counting each
    /// NPC once per tick; an NPC outside full simulation adds none (ENG-SIM-018).
    pub npc_runs: u64,
}

impl CombatTimes {
    /// Each part's share of combat's 0.9 ms per tick.
    pub const BUDGET: Self = Self {
        perception: Duration::from_micros(400),
        ai: Duration::from_micros(300),
        hits: Duration::from_micros(200),
        npc_runs: 0,
    };

    /// The parts with their names in the budget table.
    pub fn parts(&self) -> [(&'static str, Duration); 3] {
        [
            ("perception", self.perception),
            ("combat AI", self.ai),
            (
                "hit tests, projectiles, area hits, and player attacks",
                self.hits,
            ),
        ]
    }

    /// The time of all parts.
    pub fn total(&self) -> Duration {
        self.parts().iter().map(|(_, d)| *d).sum()
    }
}

/// `system`, adding the time it takes to the part `part` picks, and the NPCs it returns that
/// it ran for to [`CombatTimes::npc_runs`].
pub(crate) fn timed(
    part: fn(&mut CombatTimes) -> &mut Duration,
    mut system: impl FnMut(&mut World, &mut Context<'_>) -> usize + 'static,
) -> impl FnMut(&mut World, &mut Context<'_>) + 'static {
    move |world, cx| {
        let start = Instant::now();
        let ran = system(world, cx);
        if let Some(mut c) = world.try_resource_mut::<Combat>() {
            *part(&mut c.times) += start.elapsed();
            c.times.npc_runs += ran as u64;
        }
    }
}

/// Registers combat's components and events.
pub(crate) fn register_combat_components(world: &mut World) {
    world.register_serial::<Attacking>("attacking");
    world.register_serial::<Cooldowns>("attack_cooldowns");
    world.register_serial::<Combatant>("combatant");
    world.register_transient::<Projectile>("projectile");
    world.register_transient::<Perceived>("perceived");
    world.register_transient::<Fight>("fight");
    world.register_transient::<Knockback>("knockback");
    world.register_transient::<reduced::Struck>("struck");
    world.register_event::<HitEvent>("hit");
    world.register_event::<NoiseEvent>("noise");
}

/// Puts combat's resources in the world and registers [`WEAPON_CHOICE`], [`COMBAT_BEHAVIOR`],
/// [`ATTACK_CUES`], [`KNOCKBACK`], [`HITS`], [`PERCEPTION`], and [`OPPONENT_TRACKING`].
/// Register it with [`crate::register_animation`] and [`crate::register_physics`], whose
/// systems these are ordered against. A game may remove any of the three combat AI systems,
/// [`OPPONENT_TRACKING`], [`COMBAT_BEHAVIOR`], and [`WEAPON_CHOICE`] (ENG-CMB, Rust API): no
/// other system is placed relative to them. Each system adds its time to [`Combat`]'s
/// [`CombatTimes`].
pub fn register_combat(
    world: &mut World,
    schedule: &mut ScheduleBuilder,
    settings: CombatSettings,
) {
    world.insert_resource(settings);
    world.insert_resource(Combat::default());
    world.insert_resource(AttackSlots::default());
    world.insert_resource(reduced::ReducedGrid::default());
    // Weapon choice goes before combat behavior by registration order, both before the
    // attack cues, so each can be removed alone.
    schedule
        .add(
            Phase::Tick,
            WEAPON_CHOICE,
            timed(|t| &mut t.ai, |world, _| weapons::choose_weapons(world)),
        )
        .before(ATTACK_CUES)
        .counts_toward(BudgetRow::Ai);
    schedule
        .add(
            Phase::Tick,
            COMBAT_BEHAVIOR,
            timed(|t| &mut t.ai, |world, _| behavior::behave(world)),
        )
        .before(ATTACK_CUES)
        .counts_toward(BudgetRow::Ai);
    schedule
        .add(
            Phase::Tick,
            ATTACK_CUES,
            timed(
                |t| &mut t.hits,
                |world, _| {
                    attack::attack_cues(world);
                    0
                },
            ),
        )
        .before(crate::animation::LOCOMOTION)
        .counts_toward(BudgetRow::Ai);
    schedule
        .add(
            Phase::Tick,
            KNOCKBACK,
            timed(
                |t| &mut t.hits,
                |world, _| {
                    knockback::knock(world);
                    0
                },
            ),
        )
        .before(crate::physics::SYNC_IN)
        .counts_toward(BudgetRow::Ai);
    schedule
        .add(
            Phase::Tick,
            HITS,
            timed(
                |t| &mut t.hits,
                |world, cx| {
                    attack::hits(world, cx);
                    0
                },
            ),
        )
        .after(crate::animation::WORN)
        .counts_toward(BudgetRow::Ai);
    schedule
        .add(
            Phase::Tick,
            PERCEPTION,
            timed(|t| &mut t.perception, perception::perceive),
        )
        .after(HITS)
        .counts_toward(BudgetRow::Ai);
    schedule
        .add(
            Phase::Tick,
            OPPONENT_TRACKING,
            timed(|t| &mut t.ai, |world, _| tracking::track(world)),
        )
        .after(PERCEPTION)
        .counts_toward(BudgetRow::Ai);
}
