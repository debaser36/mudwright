//! Attacks in progress (ENG-CMB, Attacks; Hit windows; Hit targets; Hits; Rust API): starting,
//! cancelling, and reading them, requesting their cues, their hit windows, volume hits, and
//! the engagement a swept attack holds.

use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial_struct;
use mudwright_ecs::{Context, Entity, Transform, World};
use mudwright_physics::{BodyId, Layer as BodyLayer, LayerMask, Owner, Pose, QueryFilter};

use super::defs::{AttackDef, HitMode, band_of};
use super::reduced::{self, Struck};
use super::{COMBAT_REASON, Combat, CombatSettings, area, projectile, swept};
use crate::animation::{Animation, Animator, ClipEventSent, CueFinished, Layer, Priority, Request};
use crate::npc::{Engaged, FullySimulated, Inert, Npc, disengage, engage};
use crate::physics::{Physics, Player};
use crate::stream::{Persistent, Streaming};

serial_struct! {
    /// The ticks left of one attack's cooldown.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Cooldown {
        /// The attack entry.
        pub attack: String,
        /// Ticks until the attacker can start it again.
        pub ticks: u32,
    }
}

serial_struct! {
    /// An attacker's running cooldowns, saved with it (ENG-CMB, Determinism and saves).
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Cooldowns {
        /// One per attack still cooling down.
        pub left: Vec<Cooldown>,
    }
}

serial_struct! {
    /// The attack in progress on its attacker, saved with it (ENG-CMB, Attacks).
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Attacking {
        /// The attack entry.
        pub attack: String,
        /// The cue it plays, kept when the entry changes.
        pub cue: String,
        /// The index of the layer its cue plays on.
        pub layer: u8,
        /// The weapon's persistent ID; 0 for an attack without one.
        pub weapon: u64,
        /// Whether `aim` holds an aim point.
        pub aimed: bool,
        /// Where a projectile attack aims.
        pub aim: Vec3,
        /// Whether its cue has been requested from its start.
        pub begun: bool,
        /// Its hit window: 0 not yet open, 1 open, 2 closed.
        pub window: u8,
        /// The entities it has hit, by persistent ID.
        pub hit: Vec<u64>,
        /// The world targets it has hit: `terrain`, or a scenery item as `<area>#<index>`.
        pub world_hit: Vec<String>,
        /// Whether it is a swept attack, which engages its attacker (ENG-CMB, Engagement).
        pub swept: bool,
        /// Whether `socket_at` and `socket_turn` hold its weapon socket's pose in the last
        /// tick, which a swept attack casts from.
        pub posed: bool,
        /// The weapon socket's position in the last tick, in region space.
        pub socket_at: Vec3,
        /// The weapon socket's rotation in the last tick.
        pub socket_turn: Quat,
    }
}

const PENDING: u8 = 0;
pub(super) const OPEN: u8 = 1;
pub(super) const CLOSED: u8 = 2;

/// The state of an attack's hit window (ENG-CMB, Hit windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// Not yet open.
    Pending,
    /// Open: the attack tests in every tick.
    Open,
    /// Closed for good.
    Closed,
}

impl Attacking {
    /// The layer its cue plays on.
    pub fn layer(&self) -> Layer {
        Layer::ALL
            .get(usize::from(self.layer))
            .copied()
            .unwrap_or(Layer::Base)
    }

    /// Its hit window's state.
    pub fn window(&self) -> Window {
        match self.window {
            PENDING => Window::Pending,
            OPEN => Window::Open,
            _ => Window::Closed,
        }
    }
}

/// What an attack, a projectile, or an area hit hit.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HitTarget {
    /// An entity, by persistent ID.
    Entity(u64),
    /// A scenery item of an area.
    Scenery {
        /// The area.
        area: Arc<str>,
        /// The item's index in the area's scenery.
        item: u32,
    },
    /// The region's terrain.
    Terrain,
}

/// An attack or projectile connected (ENG-CMB, Hits).
#[derive(Clone, Debug, PartialEq)]
pub struct HitEvent {
    /// The attacker's persistent ID.
    pub attacker: u64,
    /// What was hit.
    pub target: HitTarget,
    /// The attack entry: the attack that hit, or that released the projectile.
    pub attack: Option<Arc<str>>,
    /// The projectile entry, for a hit by a projectile.
    pub projectile: Option<Arc<str>>,
    /// The weapon's persistent ID, if any.
    pub weapon: Option<u64>,
    /// The hit point, in region space.
    pub point: Vec3,
    /// The hit's direction, a unit vector.
    pub direction: Vec3,
    /// The body part hit; `None` for a world target.
    pub body_part: Option<Arc<str>>,
    /// For an area hit, the distance from its center to the hit point.
    pub area_distance: Option<f32>,
}

/// Why an attack didn't start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartError {
    /// No attack entry has that ID.
    UnknownAttack,
    /// The entity can't attack: it has no animator or persistent ID, is inert, or is an NPC
    /// outside full simulation.
    CantAttack,
    /// The attack is unavailable: the attacker doesn't carry its `ammo`.
    Unavailable,
    /// The attack's cooldown for this attacker hasn't passed.
    CoolingDown,
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownAttack => "no attack entry has that ID",
            Self::CantAttack => "the entity can't attack",
            Self::Unavailable => "the attacker doesn't carry the attack's ammo",
            Self::CoolingDown => "the attack's cooldown hasn't passed",
        })
    }
}

impl std::error::Error for StartError {}

/// The length of a tick, in seconds.
pub(super) fn tick_length(world: &World) -> f32 {
    world
        .try_resource::<Physics>()
        .map_or(1.0 / 60.0, |p| p.world.tick_length())
}

/// Whether attacker `id` carries the attack's `ammo`, if it has one (ENG-CMB, Attacks).
pub(super) fn available(s: &Streaming, id: u64, def: &AttackDef) -> bool {
    def.ammo.as_ref().is_none_or(|ammo| {
        s.carried_deep(id)
            .iter()
            .any(|&i| s.item_entry(i).as_deref() == Some(&**ammo))
    })
}

/// Whether the entity can attack: it isn't inert, and isn't an NPC outside full simulation.
fn can_attack(world: &World, e: Entity) -> bool {
    !world.has::<Inert>(e) && (!world.has::<Npc>(e) || world.has::<FullySimulated>(e))
}

/// Starts `attack` for `attacker`, with `aim` for a projectile attack (ENG-CMB, Rust API). An
/// attack in progress ends first. Its cue is requested from the next run of
/// [`super::ATTACK_CUES`], so an attack started before it in a tick plays in that tick.
pub fn start_attack(
    world: &mut World,
    attacker: Entity,
    attack: &str,
    aim: Option<Vec3>,
) -> Result<(), StartError> {
    let id = world
        .get::<Persistent>(attacker)
        .map(|p| p.0)
        .ok_or(StartError::CantAttack)?;
    if !world.has::<Animator>(attacker) || !can_attack(world, attacker) {
        return Err(StartError::CantAttack);
    }
    let (def, weapon) = {
        let s = world
            .try_resource::<Streaming>()
            .ok_or(StartError::UnknownAttack)?;
        let def = s
            .definitions()
            .combat()
            .attack(attack)
            .cloned()
            .ok_or(StartError::UnknownAttack)?;
        if !available(&s, id, &def) {
            return Err(StartError::Unavailable);
        }
        let weapon = s.carried_items(id).into_iter().find(|&item| {
            s.is_wielded(world, item)
                && s.item_entry(item)
                    .and_then(|entry| s.definitions().combat().weapon(&entry).cloned())
                    .is_some_and(|w| w.attacks.iter().any(|a| **a == *attack))
        });
        (def, weapon)
    };
    if world
        .get::<Cooldowns>(attacker)
        .is_some_and(|c| c.left.iter().any(|c| c.attack == attack))
    {
        return Err(StartError::CoolingDown);
    }
    // The attack in progress ends; a slot the attacker holds stays its own.
    world.remove::<Attacking>(attacker);
    let ticks = (def.cooldown / tick_length(world)).round() as u32;
    if ticks > 0 {
        let cooldown = Cooldown {
            attack: attack.to_owned(),
            ticks,
        };
        let mut cooldowns = world
            .get::<Cooldowns>(attacker)
            .map(|c| c.clone())
            .unwrap_or_default();
        cooldowns.left.push(cooldown);
        world.insert(attacker, cooldowns);
    }
    world.insert(
        attacker,
        Attacking {
            attack: attack.to_owned(),
            cue: def.cue.to_string(),
            layer: def.layer.index() as u8,
            weapon: weapon.unwrap_or(0),
            aimed: aim.is_some(),
            aim: aim.unwrap_or(Vec3::ZERO),
            swept: def.hit_mode == HitMode::Swept,
            ..Attacking::default()
        },
    );
    sync_engagement(world, attacker);
    Ok(())
}

/// Ends the attacker's attack in progress, if any (ENG-CMB, Attacks).
pub fn cancel_attack(world: &mut World, attacker: Entity) {
    end_attack(world, attacker);
}

/// Ends an attack: its window closes, it hits nothing more, and its attack slot is released.
fn end_attack(world: &mut World, attacker: Entity) {
    if world.remove::<Attacking>(attacker).is_some() {
        super::slots::release_slot(world, attacker);
    }
    sync_engagement(world, attacker);
}

/// Gives an NPC combat's engagement reason while it makes a swept attack, whoever started
/// it, its combat state engages it, or it was struck on the reduced update, and takes the
/// reason away once none holds (ENG-CMB, Engagement).
pub(super) fn sync_engagement(world: &mut World, e: Entity) {
    if !world.has::<Npc>(e) || world.has::<Inert>(e) {
        return;
    }
    let holds = world.get::<Attacking>(e).is_some_and(|a| a.swept)
        || world.has::<Struck>(e)
        || world
            .get::<super::Combatant>(e)
            .is_some_and(|c| c.engages());
    let has = world
        .get::<Engaged>(e)
        .is_some_and(|en| en.reasons.contains(COMBAT_REASON));
    if holds && !has {
        engage(world, e, COMBAT_REASON);
    } else if has && !holds {
        disengage(world, e, COMBAT_REASON);
    }
}

/// Counts down cooldowns, and requests every attack's cue on its layer at high priority:
/// restarting it in the attack's first request (ENG-ANIM, Requests).
pub(super) fn attack_cues(world: &mut World) {
    let cooling: Vec<Entity> = world
        .query::<(Entity, &Cooldowns)>()
        .map(|(e, _)| e)
        .collect();
    for e in cooling {
        let done = world.get_mut::<Cooldowns>(e).is_some_and(|mut c| {
            c.left.retain_mut(|c| {
                c.ticks = c.ticks.saturating_sub(1);
                c.ticks > 0
            });
            c.left.is_empty()
        });
        if done {
            world.remove::<Cooldowns>(e);
        }
    }
    let attacking: Vec<Entity> = world
        .query::<(Entity, &Attacking)>()
        .map(|(e, _)| e)
        .collect();
    for e in attacking {
        let Some(mut a) = world.get_mut::<Attacking>(e) else {
            continue;
        };
        let mut request = Request::cue(&a.cue, Priority::HIGH);
        if !a.begun {
            request = request.restarting();
            a.begun = true;
        }
        let layer = a.layer();
        drop(a);
        if let Some(mut animator) = world.get_mut::<Animator>(e) {
            animator.request(layer, request);
        }
    }
}

/// Moves the projectiles in flight, then steps every attack in progress after physics and the
/// pose system: ends those that ended, opens and closes hit windows and releases projectiles
/// by the tick's clip events, and runs their hit tests, which test the reduced NPCs too. It
/// sends the hit events of melee attacks in attacker persistent ID order, then those of
/// projectiles in release order; a projectile released in this tick first moves in the next.
/// A hit on a reduced NPC engages it.
pub(super) fn hits(world: &mut World, cx: &mut Context<'_>) {
    let clips: Vec<ClipEventSent> = cx.read_events(world).iter().cloned().collect();
    let finished: Vec<CueFinished> = cx.read_events(world).iter().cloned().collect();
    reduced::count_down(world);
    reduced::sync(world);
    let mut flown = Vec::new();
    let tick = tick_length(world);
    projectile::fly(world, tick, &mut flown);
    let mut attackers: Vec<(u64, Entity)> = world
        .query::<(Entity, &Persistent, &Attacking)>()
        .map(|(e, p, _)| (p.0, e))
        .collect();
    attackers.sort_unstable();
    let mut sent = Vec::new();
    for (id, e) in attackers {
        step(world, e, id, &clips, &finished, &mut sent);
    }
    sent.extend(flown);
    reduced::strike(world, &sent);
    for event in sent {
        world.send_event(event);
    }
}

/// One attack's tick.
fn step(
    world: &mut World,
    e: Entity,
    id: u64,
    clips: &[ClipEventSent],
    finished: &[CueFinished],
    sent: &mut Vec<HitEvent>,
) {
    let Some(mut a) = world.get::<Attacking>(e).map(|a| a.clone()) else {
        return;
    };
    if !a.begun {
        return;
    }
    let layer = a.layer();
    let cue = a.cue.clone();
    let mine = |entity: Entity, l: Layer, c: &str| entity == e && l == layer && c == cue;
    let playing = world
        .get::<Animator>(e)
        .is_some_and(|an| an.requested(layer).iter().any(|(c, _)| mine(e, layer, c)));
    if !playing || !can_attack(world, e) {
        end_attack(world, e);
        return;
    }
    let def = world
        .try_resource::<Streaming>()
        .and_then(|s| s.definitions().combat().attack(&a.attack).cloned());
    let Some(def) = def else {
        if let Some(mut combat) = world.try_resource_mut::<Combat>()
            && combat.removed.insert(a.attack.clone())
        {
            log::warn!(
                "the attack entry `{}` was removed; its attacks in progress end",
                a.attack
            );
        }
        end_attack(world, e);
        return;
    };
    if let Some(mut combat) = world.try_resource_mut::<Combat>()
        && !combat.removed.is_empty()
    {
        // An entry that is back warns again when it is removed again.
        combat.removed.remove(&a.attack);
    }
    // A changed entry applies from this tick: its hit mode, and with it the engagement a
    // swept attack holds (ENG-CMB, Hot reload and failures).
    let swept = def.hit_mode == HitMode::Swept;
    let resync = a.swept != swept;
    a.swept = swept;
    warn_missing_events(world, e, &a, &def);
    let mut close = false;
    let mut releases = 0;
    let mut areas = false;
    for c in clips.iter().filter(|c| mine(c.entity, c.layer, &c.cue)) {
        areas |= def
            .area
            .as_ref()
            .is_some_and(|(_, event)| *event == c.event);
        match &*c.event {
            "hit_start" if a.window == PENDING && def.hit_mode.melee() => a.window = OPEN,
            "hit_end" if a.window == OPEN => close = true,
            "release" if def.hit_mode == HitMode::Projectile => releases += 1,
            _ => {}
        }
    }
    for _ in 0..releases {
        projectile::release(world, e, id, &def, &a);
    }
    match def.hit_mode {
        HitMode::Volume if a.window == OPEN => volume_hits(world, e, id, &def, &mut a, sent),
        HitMode::Swept => swept::swept_hits(world, e, id, &def, &mut a, sent),
        _ => {}
    }
    if areas {
        area::attack_area(world, e, id, &def, &mut a, sent);
    }
    if close {
        a.window = CLOSED;
    }
    if finished.iter().any(|f| mine(f.entity, f.layer, &f.cue)) {
        end_attack(world, e);
    } else {
        world.insert(e, a);
        if resync {
            sync_engagement(world, e);
        }
    }
}

/// Logs one warning per clip set and cue, in development builds, when the attack's cue lacks
/// a clip event its hit mode or area hit needs (ENG-CMB, Hot reload and failures).
fn warn_missing_events(world: &World, e: Entity, a: &Attacking, def: &AttackDef) {
    if !cfg!(debug_assertions) {
        return;
    }
    let Some(set) = world.get::<Animator>(e).map(|an| Arc::clone(&an.clip_set)) else {
        return;
    };
    let missing: Vec<String> = {
        let Some(anim) = world.try_resource::<Animation>() else {
            return;
        };
        let Some(cue) = anim.clip_set(&set).and_then(|s| s.cue(&a.cue)) else {
            return;
        };
        let needs = match def.hit_mode {
            HitMode::Volume | HitMode::Swept => Some("hit_start"),
            HitMode::Projectile => Some("release"),
            HitMode::None => None,
        };
        needs
            .into_iter()
            .chain(def.area.as_ref().map(|(_, event)| &**event))
            .filter(|n| !cue.events.iter().any(|ev| &*ev.name == *n))
            .map(|n| format!("`{n}`"))
            .collect()
    };
    if missing.is_empty() {
        return;
    }
    if let Some(mut combat) = world.try_resource_mut::<Combat>()
        && combat.warned.insert((set.to_string(), a.cue.clone()))
    {
        log::warn!(
            "clip set {set}'s cue {:?} has no {}, which the attack `{}` needs; it never makes that hit",
            a.cue,
            missing.join(" or "),
            def.id
        );
    }
}

/// A body that hit tests find: its center, and for a character its capsule's lowest point
/// and height.
pub(super) struct Body {
    pub(super) center: Vec3,
    capsule: Option<(Vec3, f32)>,
}

impl Body {
    /// A character's capsule, with its lowest point at `feet`.
    pub(super) fn capsule(feet: Vec3, height: f32) -> Self {
        Self {
            center: feet + Vec3::Y * (height * 0.5),
            capsule: Some((feet, height)),
        }
    }

    /// Whether it is a character's capsule.
    pub(super) fn is_character(&self) -> bool {
        self.capsule.is_some()
    }
}

pub(super) fn body_of(physics: &Physics, body: BodyId) -> Option<Body> {
    let at = physics.world.pose(body)?.position;
    Some(match physics.world.capsule_size(body) {
        Some((_, height)) => Body::capsule(at, height),
        None => Body {
            center: at,
            capsule: None,
        },
    })
}

/// Whether the world layer blocks the line from `from` to `to`.
pub(super) fn blocked(physics: &Physics, from: Vec3, to: Vec3) -> bool {
    let d = to - from;
    let length = d.length();
    if length <= f32::EPSILON {
        return false;
    }
    let filter = QueryFilter::layers(BodyLayer::WORLD.mask());
    physics
        .world
        .cast_ray(from, d / length, length, filter)
        .is_some()
}

/// The body part of a target hit at `point`: the band of its capsule's height that holds the
/// point, by its character entry's body parts or the game's default; `body` for a loose
/// object (ENG-CMB, Hit targets).
pub(super) fn body_part(
    world: &World,
    target: Entity,
    id: u64,
    body: &Body,
    point: Vec3,
) -> Arc<str> {
    let fallback: Arc<str> = Arc::from("body");
    let Some((feet, height)) = body.capsule else {
        return fallback;
    };
    let s = world.try_resource::<Streaming>();
    let fighter = s.as_deref().and_then(|s| {
        let entry = if world.has::<Player>(target) {
            s.definitions().player().map(str::to_owned)
        } else {
            s.entry_of(id)
                .filter(|e| e.kind == crate::define::CHARACTER_KIND)
                .map(|e| e.id)
        }?;
        s.definitions().combat().fighter(&entry).cloned()
    });
    let settings = world.try_resource::<CombatSettings>();
    let parts = fighter
        .as_ref()
        .and_then(|f| f.body_parts.as_deref())
        .or(settings.as_deref().map(|s| &s.body_parts[..]))
        .unwrap_or_default();
    let fraction = (point.y - feet.y) / height.max(f32::EPSILON);
    band_of(parts, fraction).cloned().unwrap_or(fallback)
}

/// The horizontal unit vector along `v`, if it has a horizontal part.
pub(super) fn horizontal(v: Vec3) -> Option<Vec3> {
    Vec3::new(v.x, 0.0, v.z).try_normalize()
}

/// The entity hit, by persistent ID, a hit test has found so far: its hit point, direction,
/// and body part.
pub(super) type Found = (u64, Vec3, Vec3, Arc<str>);

/// The target that body `b` of `owner` makes for an attack: a live entity with a persistent
/// ID, not inert, and neither in `hit`, those the attack has hit, nor found in this tick.
pub(super) fn target_of(
    world: &World,
    physics: &Physics,
    (b, owner): (BodyId, &Owner),
    hit: &[u64],
    found: &[Found],
) -> Option<(u64, Entity, Body)> {
    let Owner::Entity(bits) = owner else {
        return None;
    };
    let target = Entity::from_bits(*bits);
    let tid = world.get::<Persistent>(target)?.0;
    if hit.contains(&tid) || found.iter().any(|f| f.0 == tid) || world.has::<Inert>(target) {
        return None;
    }
    Some((tid, target, body_of(physics, b)?))
}

/// The attacker's capsule center, which volume hits are measured from.
pub(super) fn capsule_center(physics: &Physics, e: Entity, t: &Transform) -> Vec3 {
    physics
        .capsule(e)
        .and_then(|b| body_of(physics, b))
        .map_or(t.translation + Vec3::Y * 0.9, |b| b.center)
}

/// Sends the hits found in a tick, by target persistent ID, and marks them hit.
pub(super) fn send_found(
    id: u64,
    def: &AttackDef,
    a: &mut Attacking,
    mut found: Vec<Found>,
    sent: &mut Vec<HitEvent>,
) {
    found.sort_by_key(|f| f.0);
    for (tid, point, direction, part) in found {
        a.hit.push(tid);
        sent.push(HitEvent {
            attacker: id,
            target: HitTarget::Entity(tid),
            attack: Some(Arc::clone(&def.id)),
            projectile: None,
            weapon: (a.weapon != 0).then_some(a.weapon),
            point,
            direction,
            body_part: Some(part),
            area_distance: None,
        });
    }
}

/// One tick of a volume attack's window: an overlap test of its volume, scaled by its weapon's
/// reach, against characters and loose objects other than the attacker, each hit once and only
/// with a line from the attacker's capsule center to its center clear of the world layer.
fn volume_hits(
    world: &World,
    e: Entity,
    id: u64,
    def: &AttackDef,
    a: &mut Attacking,
    sent: &mut Vec<HitEvent>,
) {
    let (Some(volume), Some(t)) = (def.volume, world.get::<Transform>(e).map(|t| *t)) else {
        return;
    };
    let Some(physics) = world.try_resource::<Physics>() else {
        return;
    };
    let reach = world.try_resource::<Streaming>().and_then(|s| {
        let entry = s.item_entry(a.weapon)?;
        Some(s.definitions().combat().weapon(&entry)?.reach)
    });
    let v = volume.reached(reach.unwrap_or(1.0));
    let center = t.translation + t.rotation * v.offset;
    let pose = Pose {
        position: center,
        rotation: t.rotation,
    };
    let found = overlap_hits(world, &physics, e, &t, v.shape, pose, a, true);
    send_found(id, def, a, found, sent);
}

/// The characters and loose objects other than the attacker that `shape` placed at `pose`
/// overlaps, reduced NPCs included, each hit as by an attack volume centered there: at its
/// point nearest the center, in the direction from the attacker's capsule center to its
/// center, and, with `walls`, only with that line clear of the world layer.
#[allow(clippy::too_many_arguments)]
pub(super) fn overlap_hits(
    world: &World,
    physics: &Physics,
    e: Entity,
    t: &Transform,
    shape: mudwright_physics::QueryShape,
    pose: Pose,
    a: &Attacking,
    walls: bool,
) -> Vec<Found> {
    let from = capsule_center(physics, e, t);
    let forward = horizontal(t.rotation * Vec3::NEG_Z).unwrap_or(Vec3::NEG_Z);
    let exclude = [e.to_bits()];
    let filter = QueryFilter {
        layers: LayerMask::of(&[BodyLayer::CHARACTER, BodyLayer::LOOSE_OBJECT]),
        exclude: &exclude,
    };
    let mut found: Vec<Found> = Vec::new();
    let add = |found: &mut Vec<Found>, (tid, target, body): (u64, Entity, Body), point| {
        if walls && blocked(physics, from, body.center) {
            return;
        }
        let direction = horizontal(body.center - from).unwrap_or(forward);
        let part = body_part(world, target, tid, &body, point);
        found.push((tid, point, direction, part));
    };
    for (b, owner) in physics.world.overlap(shape, pose, filter) {
        let Some(target) = target_of(world, physics, (b, &owner), &a.hit, &found) else {
            continue;
        };
        if let Some(point) = physics.world.nearest_point(b, pose.position) {
            add(&mut found, target, point);
        }
    }
    for p in reduced::overlapping(world, shape, pose, Some(e)) {
        if !a.hit.contains(&p.id) && !found.iter().any(|f| f.0 == p.id) {
            add(
                &mut found,
                (p.id, p.e, p.body()),
                p.nearest_point(pose.position),
            );
        }
    }
    found
}

#[cfg(test)]
#[path = "attack_tests.rs"]
pub(super) mod tests;
