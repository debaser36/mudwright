//! Navigation links (ENG-PHYS, Navigation links): the link component, the link kinds a game
//! registers, P1's part, which gives the navmesh each link in region space, and P2's part,
//! which runs the crossing of an NPC the crowd hands to a link. The engine's walk and jump
//! kinds move it through its movement intent; a game's kind leaves it to the game, which
//! moves it by its transform and reports [`LinkCrossed`].

use std::collections::{BTreeMap, BTreeSet};

use mudwright_core::math::Vec3;
use mudwright_core::serial::{FieldType, Serial, Value};
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{ARRIVAL_DISTANCE, MovementIntent, MovementMode, NavLink as PhysicsLink};

use crate::physics::Physics;

/// The navigation link component's registered name.
pub const NAV_LINK_COMPONENT: &str = "nav_link";
/// The engine's kind crossed by walking straight to the link's end; also a link's kind when
/// it names none.
pub const WALK_LINK: &str = "walk";
/// The engine's kind crossed by a jump toward the link's end.
pub const JUMP_LINK: &str = "jump";
/// The longest a crossing of the engine's kinds lasts, in seconds: one that hasn't reached the
/// link's end by then, such as a walk blocked by a loose object, ends where the NPC stands,
/// and the crowd plans its path again from there.
pub const MAX_CROSSING_TIME: f32 = 10.0;

/// A navigation link (ENG-PHYS, Navigation links): a connection from `start` to `end`, in
/// the entity's space, crossed by the movement of `kind`: [`WALK_LINK`], [`JUMP_LINK`], or a
/// kind a game registered with [`register_link_kind`]. An empty kind is walk. A link is
/// two-way unless `bidirectional` is false, which is also the default content gets.
#[derive(Debug, Clone, PartialEq)]
pub struct NavLink {
    pub start: Vec3,
    pub end: Vec3,
    pub kind: String,
    pub bidirectional: bool,
}

impl Default for NavLink {
    fn default() -> Self {
        NavLink {
            start: Vec3::ZERO,
            end: Vec3::ZERO,
            kind: String::new(),
            bidirectional: true,
        }
    }
}

impl Serial for NavLink {
    fn field_type() -> FieldType {
        FieldType::Struct(vec![
            ("start".to_owned(), FieldType::Vec3),
            ("end".to_owned(), FieldType::Vec3),
            ("kind".to_owned(), FieldType::String),
            ("bidirectional".to_owned(), FieldType::Bool),
        ])
    }

    fn to_value(&self) -> Value {
        Value::Struct(vec![
            ("start".to_owned(), self.start.to_value()),
            ("end".to_owned(), self.end.to_value()),
            ("kind".to_owned(), self.kind.to_value()),
            ("bidirectional".to_owned(), self.bidirectional.to_value()),
        ])
    }

    fn from_value(value: &Value) -> Option<Self> {
        Some(NavLink {
            start: Vec3::from_value(value.field("start")?)?,
            end: Vec3::from_value(value.field("end")?)?,
            kind: String::from_value(value.field("kind")?)?,
            bidirectional: bool::from_value(value.field("bidirectional")?)?,
        })
    }

    fn default_value() -> Value {
        NavLink::default().to_value()
    }
}

impl NavLink {
    /// The link in region space, for an entity at `t`.
    pub(crate) fn placed(&self, t: &Transform) -> PhysicsLink {
        let place = |p: Vec3| t.translation + t.rotation * (p * t.scale);
        PhysicsLink {
            start: place(self.start),
            end: place(self.end),
            bidirectional: self.bidirectional,
        }
    }
}

/// The link kinds a game registered, whose movement it runs itself.
#[derive(Debug, Clone, Default)]
pub struct LinkKinds(BTreeSet<String>);

impl LinkKinds {
    /// Whether `kind` is the engine's or a registered one.
    pub fn knows(&self, kind: &str) -> bool {
        Kind::of(kind).is_some() || self.0.contains(kind)
    }
}

/// Registers a game's link kind, such as a ladder, whose movement the game runs: while an NPC
/// crosses a link of the kind, it has a [`CrossingLink`] and its capsule is held, so neither
/// gravity nor its intent moves it. The game's system, before the physics steps, moves it by
/// its transform from [`CrossingLink::from`] to [`CrossingLink::to`], and then sends
/// [`LinkCrossed`]. The engine's kinds can't be registered again; false for them.
pub fn register_link_kind(world: &mut World, kind: &str) -> bool {
    if Kind::of(kind).is_some() {
        return false;
    }
    if world.try_resource::<LinkKinds>().is_none() {
        world.insert_resource(LinkKinds::default());
    }
    world.resource_mut::<LinkKinds>().0.insert(kind.to_owned());
    true
}

/// An NPC crossing a navigation link, from where the crowd handed it over until the crossing
/// ends. Transient: a save holds no paths.
#[derive(Debug, Clone, PartialEq)]
pub struct CrossingLink {
    /// The link's entity.
    pub link: Entity,
    /// The link's kind.
    pub kind: String,
    /// Where the link starts in the direction crossed, on the navmesh.
    pub from: Vec3,
    /// Where it ends in the direction crossed, on the navmesh: where the movement takes the
    /// NPC.
    pub to: Vec3,
}

/// A game's report that an NPC crossing a link of the game's kind stands at its end; the
/// crowd steers it again from the same tick's navigation on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkCrossed {
    /// The NPC.
    pub entity: Entity,
}

/// Registers the link components and event.
pub(crate) fn register_link_components(world: &mut World) {
    world.register_serial::<NavLink>(NAV_LINK_COMPONENT);
    world.register_transient::<CrossingLink>("crossing_link");
    world.register_event::<LinkCrossed>("link_crossed");
}

/// Who moves an NPC across a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Walk,
    Jump,
    Game,
}

impl Kind {
    /// The engine's kind named `name`.
    fn of(name: &str) -> Option<Kind> {
        match name {
            "" | WALK_LINK => Some(Kind::Walk),
            JUMP_LINK => Some(Kind::Jump),
            _ => None,
        }
    }
}

/// The links the navmesh has, and the crossings in progress.
#[derive(Debug, Default)]
pub(crate) struct Links {
    /// Each link's kind.
    synced: BTreeMap<Entity, String>,
    /// Links of a kind no one registered, warned about once.
    unknown: BTreeSet<Entity>,
    crossings: BTreeMap<Entity, Crossing>,
}

#[derive(Debug, Clone, Copy)]
struct Crossing {
    kind: Kind,
    to: Vec3,
    /// Seconds since the crowd handed it over.
    elapsed: f32,
    /// Whether it has been off the ground since.
    left_ground: bool,
}

impl Links {
    /// Whether an NPC crosses a link of a game's kind, whose capsule is held meanwhile.
    pub(crate) fn holds(&self, e: Entity) -> bool {
        self.crossings.get(&e).is_some_and(|c| c.kind == Kind::Game)
    }
}

/// P1's part: gives the navmesh every link of a known kind in region space, and takes away
/// those that despawned.
pub(crate) fn sync_links(world: &World, physics: &mut Physics) {
    let kinds = world
        .try_resource::<LinkKinds>()
        .map(|k| k.clone())
        .unwrap_or_default();
    let links: Vec<(Entity, NavLink, Transform)> = world
        .query::<(Entity, &NavLink, &Transform)>()
        .map(|(e, l, t)| (e, l.clone(), *t))
        .collect();
    let present: BTreeSet<Entity> = links.iter().map(|(e, ..)| *e).collect();
    let state = &mut physics.links;
    state.unknown.retain(|e| present.contains(e));
    let gone: Vec<Entity> = state
        .synced
        .keys()
        .filter(|e| !present.contains(e))
        .copied()
        .collect();
    for e in gone {
        state.synced.remove(&e);
        physics.world.set_nav_link(e.to_bits(), None);
    }
    for (e, link, t) in links {
        if !kinds.knows(&link.kind) {
            if state.unknown.insert(e) {
                log::warn!(
                    "the navigation link {e:?} has the kind `{}`, which no one registered; it is left out",
                    link.kind
                );
            }
            if state.synced.remove(&e).is_some() {
                physics.world.set_nav_link(e.to_bits(), None);
            }
            continue;
        }
        state.unknown.remove(&e);
        state.synced.insert(e, link.kind.clone());
        physics
            .world
            .set_nav_link(e.to_bits(), Some(link.placed(&t)));
    }
}

/// P2's part before the crowd: crossings that are done end, and so do those whose NPC left
/// the crowd. A walk is done once the NPC stands at the link's end, a jump once it is back on
/// the ground, and a game's kind once the game reports it. Returns the NPCs whose crossing
/// ended.
pub(crate) fn end_crossings(physics: &mut Physics, crossed: &[LinkCrossed]) -> Vec<Entity> {
    let tick = physics.world.tick_length();
    let mut ended = Vec::new();
    let entities: Vec<Entity> = physics.links.crossings.keys().copied().collect();
    for e in entities {
        let Some(body) = physics
            .capsule(e)
            .filter(|&b| physics.world.nav_link_crossing(b).is_some())
        else {
            physics.links.crossings.remove(&e);
            ended.push(e);
            continue;
        };
        let (Some(pose), Some(state)) = (physics.world.pose(body), physics.world.character(body))
        else {
            continue;
        };
        let grounded = state.mode == MovementMode::Grounded;
        let Some(c) = physics.links.crossings.get_mut(&e) else {
            continue;
        };
        c.elapsed += tick;
        c.left_ground |= !grounded;
        let done = match c.kind {
            Kind::Walk => grounded && flat(pose.position, c.to) <= ARRIVAL_DISTANCE,
            Kind::Jump => grounded && c.left_ground,
            Kind::Game => crossed.iter().any(|r| r.entity == e),
        };
        let late = c.kind != Kind::Game && c.elapsed >= MAX_CROSSING_TIME;
        if late {
            log::warn!(
                "{e:?} didn't cross its navigation link within {MAX_CROSSING_TIME} s; the crowd takes it on from {}",
                pose.position
            );
        }
        if done || late {
            physics.links.crossings.remove(&e);
            physics.world.finish_link(body);
            ended.push(e);
        }
    }
    ended
}

/// What P2 writes for crossings once the physics resource is released.
#[derive(Debug, Default)]
pub(crate) struct CrossingWrites {
    /// NPCs that started crossing a link.
    pub(crate) started: Vec<(Entity, CrossingLink)>,
    /// The intents of NPCs crossing a link.
    pub(crate) intents: Vec<(Entity, MovementIntent)>,
}

/// P2's part after the crowd: an NPC the crowd handed to a link starts crossing it, and each
/// NPC crossing a link of the engine's kinds gets the intent that kind's movement asks for:
/// toward the link's end at walking speed at most, so it stops there, with a jump on taking
/// off for a jump link. One handed to a game's kind stops, and is held from the next P1 on.
pub(crate) fn run_crossings(physics: &mut Physics, walking_speed: f32) -> CrossingWrites {
    let tick = physics.world.tick_length();
    let mut started = Vec::new();
    let mut intents = Vec::new();
    let npcs: Vec<(Entity, mudwright_physics::BodyId)> = physics.capsules().collect();
    for (e, body) in npcs {
        let Some(c) = physics.world.nav_link_crossing(body) else {
            continue;
        };
        if !physics.links.crossings.contains_key(&e) {
            let link = Entity::from_bits(c.link);
            let name = physics.links.synced.get(&link).cloned().unwrap_or_default();
            let kind = Kind::of(&name).unwrap_or(Kind::Game);
            physics.links.crossings.insert(
                e,
                Crossing {
                    kind,
                    to: c.to,
                    elapsed: 0.0,
                    left_ground: false,
                },
            );
            started.push((
                e,
                CrossingLink {
                    link,
                    kind: name,
                    from: c.from,
                    to: c.to,
                },
            ));
        }
        let (Some(crossing), Some(pose), Some(state)) = (
            physics.links.crossings.get(&e),
            physics.world.pose(body),
            physics.world.character(body),
        ) else {
            continue;
        };
        if crossing.kind == Kind::Game {
            if crossing.elapsed == 0.0 {
                intents.push((e, MovementIntent::default()));
            }
            continue;
        }
        let way = crossing.to - pose.position;
        let way = Vec3::new(way.x, 0.0, way.z);
        let speed = (way.length() / tick).min(walking_speed);
        let grounded = state.mode == MovementMode::Grounded;
        intents.push((
            e,
            MovementIntent {
                velocity: way.normalize_or_zero() * speed,
                jump: crossing.kind == Kind::Jump && grounded && !crossing.left_ground,
                ..MovementIntent::default()
            },
        ));
    }
    CrossingWrites { started, intents }
}

/// The distance between two points seen from above.
fn flat(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

#[cfg(test)]
mod tests;
