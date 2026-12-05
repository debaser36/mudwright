//! Opponent tracking (ENG-CMB, Combat AI; Rust API): known opponents, combat states, and
//! their timers, from what perception gives each NPC.

use mudwright_core::math::Vec3;
use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, World};

use super::CombatSettings;
use super::attack::{sync_engagement, tick_length};
use super::defs::CombatStyle;
use super::perception::{Perceived, hostile, live, perceivers};
use crate::define::CHARACTER_KIND;
use crate::npc::Inert;
use crate::stream::{Persistent, Resolved, Streaming};

/// An NPC's combat state (ENG-CMB, Combat AI).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CombatState {
    /// Follows its routine; combat AI only listens to perception.
    #[default]
    Calm,
    /// Heard a hostile noise: walks to its search point and looks around.
    Alerted,
    /// Chooses an opponent, wields a weapon, moves, and attacks.
    Fighting,
    /// Lost every opponent: walks to its search point and looks around.
    Searching,
}

impl CombatState {
    const ALL: [Self; 4] = [Self::Calm, Self::Alerted, Self::Fighting, Self::Searching];

    fn index(self) -> u8 {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as u8
    }

    fn of(index: u8) -> Self {
        Self::ALL
            .get(usize::from(index))
            .copied()
            .unwrap_or_default()
    }
}

serial_struct! {
    /// An entity an NPC knows as an opponent.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct KnownOpponent {
        /// Its persistent ID.
        pub id: u64,
        /// Its last known position.
        pub position: Vec3,
        /// The ticks since the NPC last perceived it.
        pub unseen: u32,
    }
}

serial_struct! {
    /// An NPC's combat AI state, saved with it (ENG-CMB, Determinism and saves). An NPC
    /// without it is Calm and knows no opponent.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Combatant {
        /// The index of its [`CombatState`].
        pub state: u8,
        /// Its known opponents.
        pub opponents: Vec<KnownOpponent>,
        /// Where it searches while Alerted or Searching.
        pub search_point: Vec3,
        /// Whether its reaction time runs: it gained a known opponent while Calm or Alerted.
        pub reacting: bool,
        /// The ticks left of its reaction time.
        pub reaction: u32,
        /// The ticks left of its search time.
        pub search: u32,
        /// The ticks left of its weapon switch time: how much longer no attack of its wielded
        /// weapon may fit before it switches.
        pub switch: u32,
        /// Whether weapon choice armed it in its fight, so it stows its weapon on returning to
        /// Calm.
        pub armed: bool,
    }
}

impl Combatant {
    /// Its combat state.
    pub fn state(&self) -> CombatState {
        CombatState::of(self.state)
    }

    fn set(&mut self, state: CombatState) {
        self.state = state.index();
    }

    /// Whether it holds combat's engagement reason: a known opponent through its reaction
    /// time, or Fighting or Searching (ENG-CMB, Engagement).
    pub(super) fn engages(&self) -> bool {
        matches!(self.state(), CombatState::Fighting | CombatState::Searching)
            || (self.reacting && !self.opponents.is_empty())
    }

    fn opponent(&mut self, id: u64) -> Option<&mut KnownOpponent> {
        self.opponents.iter_mut().find(|o| o.id == id)
    }

    /// Adds `id` as a known opponent at `position`, or updates it, as just perceived.
    fn know(&mut self, id: u64, position: Vec3) {
        match self.opponent(id) {
            Some(o) => {
                o.position = position;
                o.unseen = 0;
            }
            None => self.opponents.push(KnownOpponent {
                id,
                position,
                unseen: 0,
            }),
        }
    }

    /// Starts its reaction time of `ticks` if it gained a known opponent while Calm or
    /// Alerted.
    fn react(&mut self, ticks: u32) {
        let calm = matches!(self.state(), CombatState::Calm | CombatState::Alerted);
        if calm && !self.reacting && !self.opponents.is_empty() {
            self.reacting = true;
            self.reaction = ticks;
        }
    }

    /// Back to Calm, with nothing searched for.
    fn calm_down(&mut self) {
        self.set(CombatState::Calm);
        self.search_point = Vec3::ZERO;
        self.search = 0;
        self.switch = 0;
    }

    /// Calm, knowing no opponent; only whether it is armed stays, so weapon choice stows its
    /// weapon.
    fn forget(&mut self) {
        *self = Self {
            armed: self.armed,
            ..Self::default()
        };
    }
}

/// An NPC's combat state (ENG-CMB, Rust API).
pub fn combat_state(world: &World, npc: Entity) -> CombatState {
    world
        .get::<Combatant>(npc)
        .map_or(CombatState::Calm, |c| c.state())
}

/// Sets an NPC's combat state, and with it combat's engagement reason (ENG-CMB, Rust API).
/// Entering Alerted or Searching starts its search time.
pub fn set_combat_state(world: &mut World, npc: Entity, state: CombatState) {
    let style = style_of(world, npc);
    let ticks = ticks_of(world);
    change(world, npc, |c| {
        if state == CombatState::Calm {
            c.calm_down();
        } else {
            if matches!(state, CombatState::Alerted | CombatState::Searching) {
                c.search = ticks(style.search_time);
            }
            c.set(state);
        }
        if state == CombatState::Fighting {
            c.reacting = false;
        }
    });
}

/// Whether combat holds an NPC's routine: it isn't Calm, or knows an opponent (ENG-CMB, Combat
/// AI).
pub(crate) fn holds_routine(world: &World, npc: Entity) -> bool {
    world
        .get::<Combatant>(npc)
        .is_some_and(|c| c.state() != CombatState::Calm || !c.opponents.is_empty())
}

/// An NPC's known opponents (ENG-CMB, Rust API).
pub fn known_opponents(world: &World, npc: Entity) -> Vec<KnownOpponent> {
    world
        .get::<Combatant>(npc)
        .map(|c| c.opponents.clone())
        .unwrap_or_default()
}

/// Adds `id` as a known opponent of an NPC at `position`, or updates its last known position,
/// as perceived in this tick (ENG-CMB, Rust API). A Calm or Alerted NPC's reaction time starts
/// at once.
pub fn add_opponent(world: &mut World, npc: Entity, id: u64, position: Vec3) {
    let reaction = ticks_of(world)(style_of(world, npc).reaction_time);
    change(world, npc, |c| {
        c.know(id, position);
        c.react(reaction);
    });
}

/// Removes a known opponent of an NPC (ENG-CMB, Rust API).
pub fn remove_opponent(world: &mut World, npc: Entity, id: u64) {
    change(world, npc, |c| c.opponents.retain(|o| o.id != id));
}

/// Returns an NPC to Calm and makes it forget all its opponents (ENG-CMB, Content interface).
pub fn calm(world: &mut World, npc: Entity) {
    change(world, npc, Combatant::forget);
}

/// Returns an NPC that leaves full simulation or unloads to Calm, forgetting its opponents
/// (ENG-CMB, Combat AI); nothing for one that is Calm and knows none.
pub(crate) fn release(world: &mut World, npc: Entity) {
    if holds_routine(world, npc) {
        calm(world, npc);
    }
}

/// Whether the stored combat state of an NPC that isn't live holds its routine, as a save
/// taken in a fight gives it: derivation then leaves it where it was saved (ENG-SIM, Saves
/// and hot reload). An NPC that unloads is stored Calm, so only a load gives this.
pub(crate) fn holds_stored(streaming: &Streaming, id: u64) -> bool {
    streaming
        .stored_component(id, "combatant")
        .and_then(|v| Combatant::from_value(&v))
        .is_some_and(|c| c.state() != CombatState::Calm || !c.opponents.is_empty())
}

/// Restores combat on an entity spawned with its stored state, as after a load: each known
/// opponent that no longer exists is dropped with a warning, and combat's engagement reason
/// is added wherever Engagement says it holds, since `Engaged` isn't saved (ENG-CMB,
/// Determinism and saves).
pub(crate) fn restore(world: &mut World, streaming: &Streaming, e: Entity) {
    let gone: Vec<u64> = world
        .get::<Combatant>(e)
        .map(|c| {
            c.opponents
                .iter()
                .map(|o| o.id)
                .filter(|&id| matches!(streaming.resolve(id), Resolved::Gone | Resolved::Unknown))
                .collect()
        })
        .unwrap_or_default();
    if gone.is_empty() {
        sync_engagement(world, e);
        return;
    }
    let npc = world.get::<Persistent>(e).map_or(0, |p| p.0);
    for id in &gone {
        log::warn!("{npc:#x} drops its known opponent {id:#x}, which no longer exists");
    }
    change(world, e, |c| c.opponents.retain(|o| !gone.contains(&o.id)));
}

/// Applies `f` to an NPC's [`Combatant`], keeping it only while it differs from Calm with
/// nothing known, and syncs the engagement reason.
pub(super) fn change(world: &mut World, npc: Entity, f: impl FnOnce(&mut Combatant)) {
    let mut c = stored(world, npc);
    f(&mut c);
    store(world, npc, c);
}

fn stored(world: &World, npc: Entity) -> Combatant {
    world
        .get::<Combatant>(npc)
        .map(|c| c.clone())
        .unwrap_or_default()
}

fn store(world: &mut World, npc: Entity, c: Combatant) {
    if c == Combatant::default() {
        world.remove::<Combatant>(npc);
    } else if world.get::<Combatant>(npc).is_none_or(|old| *old != c) {
        world.insert(npc, c);
    }
    sync_engagement(world, npc);
}

/// An NPC's combat style: its character entry's over the game's default style.
pub(super) fn style_of(world: &World, npc: Entity) -> CombatStyle {
    let defaults = world
        .try_resource::<CombatSettings>()
        .map(|s| s.style)
        .unwrap_or_default();
    let Some(s) = world.try_resource::<Streaming>() else {
        return defaults;
    };
    let id = world.get::<crate::stream::Persistent>(npc).map(|p| p.0);
    let entry = id
        .and_then(|id| s.entry_of(id))
        .filter(|e| e.kind == CHARACTER_KIND);
    s.definitions()
        .combat()
        .style(entry.as_ref().map(|e| e.id.as_str()), defaults)
}

/// Converts seconds to whole ticks.
pub(super) fn ticks_of(world: &World) -> impl Fn(f32) -> u32 + use<> {
    let tick = tick_length(world);
    move |seconds| (seconds / tick).round() as u32
}

/// Whether a known opponent stays known: live, not inert, and still hostile.
fn valid(world: &World, npc: u64, id: u64) -> bool {
    live(world, id).is_some_and(|e| !world.has::<Inert>(e)) && hostile(world, npc, id)
}

/// Applies each perceiving NPC's [`Perceived`] to its known opponents and combat state, in
/// persistent ID order (ENG-CMB, Combat AI). Returns how many NPCs it ran for.
pub(super) fn track(world: &mut World) -> usize {
    let ticks = ticks_of(world);
    let npcs = perceivers(world);
    let ran = npcs.len();
    for (id, e) in npcs {
        let perceived = world
            .get::<Perceived>(e)
            .map(|p| p.clone())
            .unwrap_or_default();
        let style = style_of(world, e);
        let mut c = stored(world, e);
        step(world, id, &perceived, &style, &ticks, &mut c);
        store(world, e, c);
    }
    ran
}

/// One NPC's tick of opponent tracking: the tick passes for its timers and opponents, then
/// what it perceived updates its opponents, its search, and its state.
fn step(
    world: &World,
    id: u64,
    p: &Perceived,
    style: &CombatStyle,
    ticks: &dyn Fn(f32) -> u32,
    c: &mut Combatant,
) {
    let state = c.state();
    for o in &mut c.opponents {
        o.unseen = o.unseen.saturating_add(1);
    }
    if c.reacting {
        c.reaction = c.reaction.saturating_sub(1);
    }
    if matches!(state, CombatState::Alerted | CombatState::Searching) {
        c.search = c.search.saturating_sub(1);
    }
    // The opponent it lost last, which gives the point it searches.
    let mut lost: Option<KnownOpponent> = None;
    let mut forget = |c: &mut Combatant, keep: &dyn Fn(&KnownOpponent) -> bool| {
        c.opponents.retain(|o| {
            let kept = keep(o);
            if !kept && lost.as_ref().is_none_or(|l| o.unseen <= l.unseen) {
                lost = Some(o.clone());
            }
            kept
        });
    };
    if p.checked {
        forget(c, &|o| valid(world, id, o.id));
    }
    for &(seen, at) in &p.seen {
        if valid(world, id, seen) {
            c.know(seen, at);
        }
    }
    let memory = ticks(style.memory_time);
    forget(c, &|o| o.unseen <= memory);
    for n in p.heard.iter().filter(|n| hostile(world, id, n.cause)) {
        if let Some(o) = c.opponent(n.cause) {
            o.position = n.point;
            o.unseen = 0;
        }
        if state != CombatState::Fighting {
            if c.state() == CombatState::Calm {
                c.set(CombatState::Alerted);
            }
            c.search_point = n.point;
            c.search = ticks(style.search_time);
        }
    }
    match c.state() {
        CombatState::Calm | CombatState::Alerted => {
            if c.opponents.is_empty() {
                c.reacting = false;
                c.reaction = 0;
            }
            c.react(ticks(style.reaction_time));
            if c.reacting && c.reaction == 0 {
                c.set(CombatState::Fighting);
                c.reacting = false;
                c.search = 0;
            } else if c.state() == CombatState::Alerted && c.search == 0 {
                c.calm_down();
            }
        }
        CombatState::Fighting => {
            if c.opponents.is_empty() {
                c.set(CombatState::Searching);
                c.search_point = lost.map_or(c.search_point, |o| o.position);
                c.search = ticks(style.search_time);
            }
        }
        CombatState::Searching => {
            if !c.opponents.is_empty() {
                c.set(CombatState::Fighting);
                c.search = 0;
            } else if c.search == 0 {
                c.calm_down();
            }
        }
    }
}
