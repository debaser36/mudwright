//! The world layer's side of physics (ENG-PHYS, Physics crate and the world layer): the
//! physics world as a resource, the colliders of each area's scenery, the capsules of
//! characters and the bodies of loose objects and moving platforms and their sync with the
//! ECS, holding them in areas that aren't loaded, the physics state a save holds, the
//! movement intent, and the player-movement system, the navmesh tiles around navigation
//! invokers, and the navigation targets the crowd steers NPCs to.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_assets::Assets;
use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Context, Entity, Phase, ScheduleBuilder, Transform, With, World};
use mudwright_physics::{
    BodyId, CharacterDesc, CharacterSettings, MovementIntent, NavAgent, NavTiles, Owner,
    PhysicsWorld, Pose,
};
use mudwright_platform::{ActionId, InputSnapshot};

use crate::bounds::Aabb;
use crate::npc::{FullySimulated, Inert, Npc};
use crate::stream::{Persistent, SceneryItem, Streaming};

mod loose;
mod movement;
mod navigation;
mod reload;
mod rescue;
mod saved;
mod scenery;
mod statics;
mod times;

pub use loose::{BodyCollision, DynamicBody, LooseObject, Mass, load_body_collision};
pub(crate) use loose::{CollisionLoads, Parts, VolumeShape, volume_asset, waits_for_body};
pub use movement::Movement;
pub(crate) use movement::{check_movement, fit_warning, movement_field};
pub use navigation::{NAVIGATION, NAVIGATION_RADIUS_BEYOND_FULL, NavTarget, step_navigation};
pub use rescue::PlayerStuck;
pub use saved::{CharacterMotion, MovingPlatform, PlatformCrushed, Velocity};
pub use scenery::{COLLIDER_SLICE, MIN_COLLIDERS_PER_FRAME};
pub(crate) use scenery::{ColliderSlice, SceneryColliders};
pub use statics::StaticBody;
pub use times::PhysicsTimes;

/// The test helpers for collision assets and scenery, for the tests of other modules.
#[cfg(test)]
pub(crate) use scenery::tests as scenery_tests;

/// P1: creates and removes character capsules, loose object bodies, trigger sensors, water
/// bodies, and the bodies of doors, platforms, and static entities, copies transforms that
/// code changed, holds the loose objects and the characters other than the player that stand
/// in an area that isn't loaded, applies door requests, and moves platforms toward their
/// targets.
pub const SYNC_IN: &str = "physics_sync_in";
/// P3: each character controller moves its capsule by the character's movement intent.
pub const CHARACTERS: &str = "physics_characters";
/// P4: the solver advances loose objects and moving platforms by one tick.
pub const STEP: &str = "physics_step";
/// P5: triggers detect enter and exit and queue their effects.
pub const TRIGGERS: &str = "physics_triggers";
/// P6: the new transforms of characters, loose objects, and moving platforms are written to
/// their components, with the state a save holds, and crushed events are sent.
pub const SYNC_OUT: &str = "physics_sync_out";
/// The engine's player-movement system, which a game may remove and replace (ENG-PHYS-016).
pub const PLAYER_MOVEMENT: &str = "player_movement";

/// Marks the player's entity.
#[derive(Debug, Clone, Copy, Default)]
pub struct Player;

/// The character settings a game sets at registration; without this resource, characters
/// use the engine's defaults.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CharacterDefaults(pub CharacterSettings);

/// A character touched ground after falling (ENG-PHYS, Character movement).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landed {
    /// The character.
    pub entity: Entity,
    /// Its downward speed at the start of the tick in which it touched ground, in m/s.
    pub impact_speed: f32,
}

/// The physics world of the active region, the capsules of the world's characters, and the
/// bodies of its loose objects.
pub struct Physics {
    /// The physics world.
    pub world: PhysicsWorld,
    characters: BTreeMap<Entity, Synced>,
    loose: BTreeMap<Entity, loose::LooseBody>,
    pub(crate) loads: loose::CollisionLoads,
    pub(crate) triggers: BTreeMap<Entity, crate::trigger::TriggerState>,
    waters: BTreeMap<Entity, crate::water::WaterState>,
    pub(crate) doors: BTreeMap<Entity, crate::door::DoorBody>,
    platforms: BTreeMap<Entity, saved::PlatformBody>,
    pub(crate) scenery: SceneryColliders,
    statics: BTreeMap<Entity, statics::StaticEntity>,
    /// The navmesh tiles around navigation invokers, which step 2 keeps built.
    pub nav: NavTiles,
    pub(crate) links: crate::nav_link::Links,
    times: PhysicsTimes,
    /// The region terrain's body, with the generation of the terrain it was built from.
    pub(crate) terrain: Option<(u64, BodyId)>,
    /// The terrain kind's count of the body's height field, which goes with the body.
    pub(crate) terrain_memory: Option<mudwright_assets::Charge>,
    /// The surface tag of each layer of the terrain the body was built from.
    pub(crate) terrain_surfaces: Arc<[Option<Arc<str>>]>,
}

/// An entity's body, and the transform the last sync left on the entity.
#[derive(Debug, Clone, Copy)]
struct Synced {
    body: BodyId,
    written: Transform,
}

impl Physics {
    /// The physics world `world`, with no character capsules or loose objects yet.
    pub fn new(world: PhysicsWorld) -> Self {
        Self {
            world,
            characters: BTreeMap::new(),
            loose: BTreeMap::new(),
            loads: loose::CollisionLoads::default(),
            triggers: BTreeMap::new(),
            waters: BTreeMap::new(),
            doors: BTreeMap::new(),
            platforms: BTreeMap::new(),
            scenery: SceneryColliders::default(),
            statics: BTreeMap::new(),
            nav: NavTiles::new(NavAgent::default()),
            links: crate::nav_link::Links::default(),
            times: PhysicsTimes::default(),
            terrain: None,
            terrain_memory: None,
            terrain_surfaces: Arc::from([]),
        }
    }

    /// The body of the region's terrain, once its height field is in.
    pub fn terrain_body(&self) -> Option<BodyId> {
        self.terrain.map(|(_, body)| body)
    }

    /// The body of the entity's capsule, if it has one.
    pub fn capsule(&self, entity: Entity) -> Option<BodyId> {
        self.characters.get(&entity).map(|c| c.body)
    }

    /// The body of a loose object, if it has one.
    pub fn loose_body(&self, entity: Entity) -> Option<BodyId> {
        self.loose.get(&entity).and_then(loose::LooseBody::body)
    }

    /// The kinematic body of a door, if it has one.
    pub fn door_body(&self, entity: Entity) -> Option<BodyId> {
        self.doors
            .get(&entity)
            .and_then(crate::door::DoorBody::body)
    }

    /// The body of a water entity, if it has one.
    pub fn water_body(&self, entity: Entity) -> Option<BodyId> {
        self.waters
            .get(&entity)
            .and_then(crate::water::WaterState::body)
    }

    /// The kinematic body of a moving platform, if it has one.
    pub fn platform_body(&self, entity: Entity) -> Option<BodyId> {
        self.platforms
            .get(&entity)
            .and_then(saved::PlatformBody::body)
    }

    /// Whether the moving platform stopped short of its target in this tick's P1, at a
    /// character or loose object it doesn't carry (ENG-PHYS-078).
    pub fn platform_blocked(&self, entity: Entity) -> bool {
        self.platform_body(entity)
            .and_then(|b| self.world.platform_blocked(b))
            .unwrap_or(false)
    }

    /// Every character's capsule, in entity order.
    pub(crate) fn capsules(&self) -> impl Iterator<Item = (Entity, BodyId)> + '_ {
        self.characters.iter().map(|(&e, c)| (e, c.body))
    }

    fn entity_of(&self, body: BodyId) -> Option<Entity> {
        self.characters
            .iter()
            .find(|(_, c)| c.body == body)
            .map(|(&e, _)| e)
    }
}

/// Step 2's part of spawning an area (ENG-PHYS, Physics crate and the world layer): inserts
/// colliders of its scenery `items` within the frame's slice, and returns whether all of
/// them are in. Without physics there is nothing to insert.
pub(crate) fn insert_scenery(
    world: &mut World,
    assets: &Assets,
    area: &str,
    items: &Arc<[SceneryItem]>,
    slice: &mut ColliderSlice,
) -> bool {
    let replacements = world.replacements();
    let Some(mut guard) = world.try_resource_mut::<Physics>() else {
        return true;
    };
    let p = &mut *guard;
    p.scenery.forget_replaced(replacements);
    p.scenery.insert(&mut p.world, assets, area, items, slice)
}

/// Step 2's part of unloading: removes the colliders of areas whose scenery is no longer
/// `present`, within what is left of the frame's slice.
pub(crate) fn sweep_scenery(world: &mut World, present: &BTreeSet<&str>, slice: ColliderSlice) {
    if let Some(mut guard) = world.try_resource_mut::<Physics>() {
        let p = &mut *guard;
        p.scenery.sweep(&mut p.world, present, slice);
    }
}

/// Registers the world layer's physics components and events.
pub(crate) fn register_physics_components(world: &mut World) {
    world.register_transient::<Player>("player");
    world.register_transient::<MovementIntent>("movement_intent");
    world.register_transient::<NavTarget>("nav_target");
    loose::register_loose_components(world);
    saved::register_saved_components(world);
    world.register_serial::<StaticBody>("static_body");
    world.register_event::<Landed>("landed");
    crate::trigger::register_trigger_components(world);
    crate::water::register_water_components(world);
    crate::door::register_door_components(world);
    crate::nav_link::register_link_components(world);
}

/// Puts `physics` in the world and registers the physics steps, at the end
/// of the tick phase: P1 to P6 (ENG-PHYS, Physics crate and the world layer). Game
/// systems that decide movement go before [`SYNC_IN`]. Each step adds its time to its part
/// of the budget ([`Physics::take_times`]).
pub fn register_physics(world: &mut World, schedule: &mut ScheduleBuilder, physics: PhysicsWorld) {
    use times::timed;
    world.insert_resource(Physics::new(physics));
    world.insert_resource(PlayerStuck::default());
    schedule
        .add(Phase::Tick, SYNC_IN, timed(|t| &mut t.sync, sync_in))
        .counts_toward(BudgetRow::Physics);
    schedule
        .add(Phase::Tick, NAVIGATION, navigation::navigate)
        .counts_toward(BudgetRow::Physics);
    schedule
        .add(
            Phase::Tick,
            CHARACTERS,
            timed(|t| &mut t.characters, |world, _| move_characters(world)),
        )
        .counts_toward(BudgetRow::Physics);
    schedule
        .add(
            Phase::Tick,
            STEP,
            timed(
                |t| &mut t.step,
                |world, _| {
                    if let Some(mut p) = world.try_resource_mut::<Physics>() {
                        p.world.step();
                    }
                },
            ),
        )
        .counts_toward(BudgetRow::Physics);
    schedule
        .add(
            Phase::Tick,
            TRIGGERS,
            timed(|t| &mut t.sync, crate::trigger::detect_triggers),
        )
        .counts_toward(BudgetRow::Physics);
    schedule
        .add(
            Phase::Tick,
            SYNC_OUT,
            timed(|t| &mut t.sync, |world, _| sync_out(world)),
        )
        .counts_toward(BudgetRow::Physics);
}

/// Whether the entity is a character with a solid capsule: the player, or a fully simulated
/// NPC that isn't inert (ENG-PHYS, Characters meeting characters).
fn solid(world: &World, e: Entity) -> bool {
    (world.has::<Player>(e) || world.has::<FullySimulated>(e)) && !world.has::<Inert>(e)
}

/// The characters that should have a capsule, with their persistent IDs and transforms.
fn solid_characters(world: &World) -> BTreeMap<Entity, (u64, Transform)> {
    let players = world
        .query::<(Entity, &Persistent, &Transform, With<Player>)>()
        .map(|(e, p, t, _)| (e, (p.0, *t)));
    let npcs = world
        .query::<(Entity, &Persistent, &Transform, With<Npc>)>()
        .map(|(e, p, t, _)| (e, (p.0, *t)));
    players
        .chain(npcs)
        .filter(|(e, _)| solid(world, *e))
        .collect()
}

/// The settings of the character with persistent ID `id`: the `defaults`, with its routine's
/// pace as the walking speed (ENG-SIM, Daily routines), and what its character entry's
/// `movement` table sets in their place (ENG-PHYS, Character movement).
pub(crate) fn character_settings(
    world: &World,
    id: u64,
    defaults: CharacterSettings,
) -> CharacterSettings {
    let Some(s) = world.try_resource::<Streaming>() else {
        return defaults;
    };
    let Some(entry) = s
        .entry_of(id)
        .filter(|e| e.kind == crate::define::CHARACTER_KIND)
    else {
        return defaults;
    };
    let mut settings = defaults;
    if let Some(r) = s.definitions().routine(&entry.id) {
        settings.walking_speed = r.pace;
    }
    s.definitions()
        .movement(&entry.id)
        .map_or(settings, |m| m.apply(settings))
}

fn pose_of(t: &Transform) -> Pose {
    Pose {
        position: t.translation,
        rotation: t.rotation,
    }
}

/// The bounds of the active areas that don't count as loaded. A loose object or a character
/// other than the player whose position lies in one is held (ENG-PHYS, Loose objects); an area
/// that isn't active never loads, so it holds nothing. An area that starts unloading no longer
/// counts as loaded, so what it holds is held before any of its colliders is removed.
fn unloaded_bounds(world: &World) -> Vec<Aabb> {
    let Some(s) = world.try_resource::<Streaming>() else {
        return Vec::new();
    };
    s.table()
        .areas
        .values()
        .filter(|a| s.is_active(&a.id) && !s.is_loaded(&a.id))
        .filter_map(|a| a.bounds)
        .collect()
}

/// P1, Sync in.
fn sync_in(world: &mut World, cx: &mut Context<'_>) {
    crate::door::record_closed_poses(world);
    let wanted = solid_characters(world);
    let unloaded = unloaded_bounds(world);
    let mut held: BTreeSet<Entity> = wanted
        .iter()
        .filter(|(e, (_, t))| {
            !world.has::<Player>(**e)
                && unloaded.iter().any(|b| b.distance_to(t.translation) <= 0.0)
        })
        .map(|(e, _)| *e)
        .collect();
    let settings = world
        .try_resource::<CharacterDefaults>()
        .map(|d| d.0)
        .unwrap_or_default();
    let focus = world
        .query::<(&Transform, With<Player>)>()
        .map(|(t, _)| t.translation)
        .next();
    let Some(mut guard) = world.try_resource_mut::<Physics>() else {
        return;
    };
    let physics = &mut *guard;
    // An NPC crossing a link of a game's kind is moved by the game.
    held.extend(wanted.keys().filter(|&&e| physics.links.holds(e)));
    // Capsules of characters that despawned, left full simulation, or became inert.
    let gone: Vec<Entity> = physics
        .characters
        .keys()
        .filter(|e| !wanted.contains_key(e))
        .copied()
        .collect();
    for e in &gone {
        if let Some(c) = physics.characters.remove(e) {
            physics.world.remove_body(c.body);
        }
    }
    // New capsules, in persistent ID order, and transforms that code changed since the last
    // sync, such as a teleport.
    let mut order: Vec<(u64, Entity, Transform)> =
        wanted.into_iter().map(|(e, (id, t))| (id, e, t)).collect();
    order.sort_unstable_by_key(|(id, ..)| *id);
    for (id, e, t) in order {
        match physics.characters.get_mut(&e) {
            Some(c) => {
                if c.written != t {
                    physics.world.set_pose(c.body, pose_of(&t));
                    c.written = t;
                }
            }
            None => {
                let body = physics.world.add_character(CharacterDesc {
                    position: t.translation,
                    settings: character_settings(world, id, settings),
                    owner: Owner::Entity(e.to_bits()),
                    persistent_id: id,
                });
                if t.rotation != Quat::IDENTITY {
                    physics.world.set_pose(body, pose_of(&t));
                }
                if let Some(m) = world.get::<CharacterMotion>(e) {
                    physics
                        .world
                        .restore_motion(body, m.mode(), m.vertical_speed);
                }
                physics.characters.insert(e, Synced { body, written: t });
            }
        }
        if let Some(c) = physics.characters.get(&e) {
            physics.world.set_held(c.body, held.contains(&e));
        }
    }
    if let Some(focus) = focus {
        physics.world.set_focus(focus);
    }
    statics::sync_statics(world, physics);
    let bodiless = loose::sync_loose(world, physics, &unloaded);
    crate::trigger::sync_triggers(
        world,
        &mut physics.world,
        &mut physics.triggers,
        &physics.loads,
    );
    crate::water::sync_waters(
        world,
        &mut physics.world,
        &mut physics.waters,
        &physics.loads,
    );
    crate::door::sync_doors(world, cx, physics);
    crate::nav_link::sync_links(world, physics);
    saved::sync_platforms(world, physics);
    physics.world.move_platforms();
    drop(guard);
    // What a save holds of a capsule or body that is gone no longer applies.
    for e in gone {
        world.remove::<CharacterMotion>(e);
    }
    for e in bodiless {
        world.remove::<Velocity>(e);
    }
}

/// P3, Characters: the moves, then the rescue of characters that are stuck.
fn move_characters(world: &mut World) {
    let stuck = {
        let Some(mut physics) = world.try_resource_mut::<Physics>() else {
            return;
        };
        move_capsules(world, &mut physics)
    };
    rescue::rescue(world, stuck);
}

/// Moves every capsule by its character's intent and sends the landings; returns the
/// characters that became stuck.
fn move_capsules(world: &World, physics: &mut Physics) -> Vec<BodyId> {
    for (&e, c) in &physics.characters {
        let Some(mut intent) = world.get_mut::<MovementIntent>(e) else {
            physics.world.set_intent(c.body, MovementIntent::default());
            continue;
        };
        physics.world.set_intent(c.body, *intent);
        // A jump is a request for one tick.
        if intent.jump {
            intent.jump = false;
        }
    }
    physics.world.move_characters();
    for landing in physics.world.take_landings() {
        if let Some(entity) = physics.entity_of(landing.body) {
            world.send_event(Landed {
                entity,
                impact_speed: landing.impact_speed,
            });
        }
    }
    physics.world.take_stuck()
}

/// P6, Sync out.
fn sync_out(world: &mut World) {
    let mut motions = Vec::new();
    let mut velocities = Vec::new();
    let crushed = {
        let Some(mut physics) = world.try_resource_mut::<Physics>() else {
            return;
        };
        let physics = &mut *physics;
        for (&e, c) in &mut physics.characters {
            write_back(world, &physics.world, e, c);
            if let Some(state) = physics.world.character(c.body) {
                motions.push((e, CharacterMotion::new(state.mode, state.vertical_speed)));
            }
        }
        for (&e, l) in &mut physics.loose {
            if let Some(s) = l.synced() {
                write_back(world, &physics.world, e, s);
                if let Some(v) = saved::loose_velocity(&physics.world, s.body) {
                    velocities.push((e, v));
                }
            }
        }
        for (&e, p) in &mut physics.platforms {
            if let Some(s) = p.synced() {
                write_back(world, &physics.world, e, s);
                velocities.push((e, saved::velocity(&physics.world, s.body)));
            }
        }
        saved::crushed(&mut physics.world)
    };
    for (e, m) in motions {
        set(world, e, Some(m));
    }
    for (e, v) in velocities {
        set(world, e, v);
    }
    for c in crushed {
        world.send_event(c);
    }
}

/// Gives `e` the component `value`, or takes it away for `None`, changing nothing that is
/// already so.
fn set<T: PartialEq + 'static>(world: &mut World, e: Entity, value: Option<T>) {
    match value {
        Some(v) => {
            if let Some(mut c) = world.get_mut::<T>(e) {
                if *c != v {
                    *c = v;
                }
                return;
            }
            world.insert(e, v);
        }
        None => {
            if world.has::<T>(e) {
                world.remove::<T>(e);
            }
        }
    }
}

/// Writes a body's pose to its entity's transform, if it moved.
fn write_back(world: &World, physics: &PhysicsWorld, e: Entity, s: &mut Synced) {
    let Some(pose) = physics.pose(s.body) else {
        return;
    };
    let Some(mut t) = world.get_mut::<Transform>(e) else {
        return;
    };
    if t.translation != pose.position || t.rotation != pose.rotation {
        t.translation = pose.position;
        t.rotation = pose.rotation;
    }
    s.written = *t;
}

/// The actions the player-movement system reads: a 2D move axis, and jump, crouch, and run
/// buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerActions {
    /// Moving: +Y forward, +X right, relative to the camera.
    pub movement: ActionId,
    /// Jumping, and swimming up while held.
    pub jump: ActionId,
    /// Crouching while held, and swimming down.
    pub crouch: ActionId,
    /// Each press toggles between walking and running.
    pub run: ActionId,
}

/// The tick's input snapshot, which the main loop puts in before each tick.
#[derive(Debug, Clone, PartialEq)]
pub struct TickInput(pub InputSnapshot);

/// The rotation of the camera the player moves relative to, which the game's camera sets.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MovementCamera(pub Quat);

/// Registers the engine's player-movement system, [`PLAYER_MOVEMENT`], at the end of the tick
/// phase: it turns the actions into the player's movement intent, relative to the camera
/// (ENG-PHYS, Physics crate and the world layer). Register it before [`register_physics`].
pub fn register_player_movement(schedule: &mut ScheduleBuilder, actions: PlayerActions) {
    let mut running = false;
    schedule
        .add(Phase::Tick, PLAYER_MOVEMENT, move |world, _| {
            let Some(intent) = player_intent(world, &actions, &mut running) else {
                return;
            };
            let players: Vec<Entity> = world.query::<(Entity, &Player)>().map(|(e, _)| e).collect();
            for e in players {
                world.insert(e, intent);
            }
        })
        .counts_toward(BudgetRow::Physics);
}

/// The intent the tick's input asks for, toggling `running` on a press of run.
fn player_intent(
    world: &World,
    actions: &PlayerActions,
    running: &mut bool,
) -> Option<MovementIntent> {
    let input = world.try_resource::<TickInput>()?;
    let input = &input.0;
    if input.button(actions.run).presses % 2 == 1 {
        *running = !*running;
    }
    let settings = world
        .try_resource::<CharacterDefaults>()
        .map(|d| d.0)
        .unwrap_or_default();
    let camera = world
        .try_resource::<MovementCamera>()
        .map_or(Quat::IDENTITY, |c| c.0);
    let axis = input.axis2(actions.movement);
    let forward = flat(camera * Vec3::NEG_Z).or_else(|| flat(camera * Vec3::Y))?;
    let right = Vec3::new(-forward.z, 0.0, forward.x);
    let mut direction = right * axis.x + forward * axis.y;
    if direction.length() > 1.0 {
        direction = direction.normalize();
    }
    let speed = if *running {
        settings.running_speed
    } else {
        settings.walking_speed
    };
    let jump = input.button(actions.jump);
    let crouch = input.button(actions.crouch);
    Some(MovementIntent {
        velocity: direction * speed,
        vertical: f32::from(u8::from(jump.down)) - f32::from(u8::from(crouch.down)),
        jump: jump.presses > 0,
        crouch: crouch.down,
        ..MovementIntent::default()
    })
}

/// A direction's horizontal part, normalized; `None` if it points straight up or down.
fn flat(v: Vec3) -> Option<Vec3> {
    let h = Vec3::new(v.x, 0.0, v.z);
    (h.length() > 1.0e-4).then(|| h.normalize())
}

#[cfg(test)]
mod tests;
