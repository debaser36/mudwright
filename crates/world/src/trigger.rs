//! Triggers (ENG-PHYS, Triggers): the trigger component and its compiled logic, the sensor
//! bodies Sync in keeps for enabled triggers, and P5, which detects enter and exit and queues
//! their effects.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_content::{
    Checked, CompiledCondition, CompiledEffect, ComponentLogic, Field, FieldType, LogicRegistry,
    RunValue, Schema, Type, Value, ValueKind, eval,
};
use mudwright_core::math::Vec3;
use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::{Context, Entity, Transform, Without, World};
use mudwright_physics::{
    BodyDesc, BodyId, BodyKind, DEFAULT_MASS, Layer, Owner, PhysicsWorld, Pose, Shape,
};

use crate::access::{id_of, remove, write};
use crate::effects::{
    Effect, EffectCx, LogicFns, SharedLogic, WorldEnv, content_effects_bound, queue_effect,
};
use crate::physics::{CollisionLoads, Physics, Player, VolumeShape, volume_asset};
use crate::stream::Persistent;

/// The trigger component's registered name.
pub const TRIGGER_COMPONENT: &str = "trigger";
/// The registered name of the saved component that disables a trigger.
pub const TRIGGER_DISABLED: &str = "trigger_disabled";
/// The name a trigger's condition and effects give the entity entering or leaving
/// (ADR-0013).
pub const OTHER: &str = "other";
/// The effect that enables a trigger: `enable_trigger(entity)`.
pub const ENABLE_TRIGGER: &str = "enable_trigger";
/// The effect that disables a trigger: `disable_trigger(entity)`.
pub const DISABLE_TRIGGER: &str = "disable_trigger";

serial_struct! {
    /// A trigger (ENG-PHYS, Triggers): its shape, centred on the entity, and the source of
    /// its logic. `shape` is `box` (`size`, the full size), `sphere` (`radius`), `capsule`
    /// (`radius`, and `height` including the caps, along Y), or `asset` (`asset`, a model
    /// whose file's collision asset gives the shape). An empty condition counts only the
    /// player. The compiled logic comes with the place entry ([`PlacedLogic`]).
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Trigger {
        pub shape: String,
        pub size: Vec3,
        pub radius: f32,
        pub height: f32,
        pub asset: String,
        pub condition: String,
        pub enter: Vec<String>,
        pub exit: Vec<String>,
    }
}

serial_struct! {
    /// A disabled trigger: it detects nothing and runs no effects (ENG-PHYS-071).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct TriggerDisabled {}
}

/// The compiled logic of a placed entity's components, by path in its component table, such
/// as `trigger.condition`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EntityLogic {
    /// `<place>#<name>`, which the effects' messages name.
    pub source: String,
    /// Its conditions.
    pub conditions: Vec<(String, CompiledCondition)>,
    /// Its effect lists.
    pub effects: Vec<(String, Vec<CompiledEffect>)>,
}

impl EntityLogic {
    /// The logic of the entity `name` in a checked place entry, if its components hold any.
    pub(crate) fn of_placed(entry: &Checked, name: &str) -> Option<Arc<Self>> {
        let prefix = format!("entities#{name}.components.");
        let strip = |path: &str| path.strip_prefix(&prefix).map(str::to_owned);
        let conditions: Vec<(String, CompiledCondition)> = entry
            .conditions
            .iter()
            .filter_map(|(p, c)| Some((strip(p)?, c.clone())))
            .collect();
        let effects: Vec<(String, Vec<CompiledEffect>)> = entry
            .effects
            .iter()
            .filter_map(|(p, l)| Some((strip(p)?, l.clone())))
            .collect();
        (!conditions.is_empty() || !effects.is_empty()).then(|| {
            Arc::new(Self {
                source: format!("{}#{name}", entry.entry.id),
                conditions,
                effects,
            })
        })
    }

    /// The condition at `path`.
    pub fn condition(&self, path: &str) -> Option<&CompiledCondition> {
        self.conditions
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, c)| c)
    }

    /// The effect list at `path`; empty if there is none.
    pub fn effects(&self, path: &str) -> &[CompiledEffect] {
        self.effects
            .iter()
            .find(|(p, _)| p == path)
            .map_or(&[], |(_, l)| l.as_slice())
    }
}

/// The compiled logic of a placed entity's components, which spawning attaches.
#[derive(Debug, Clone)]
pub struct PlacedLogic(pub Arc<EntityLogic>);

/// An entity that spawned with its area or from a loaded save: inside a trigger at the
/// next P5, it counts as inside without an enter. P5 removes the mark, except from a loose
/// object whose body waits for its collision to load.
#[derive(Debug, Clone, Copy, Default)]
pub struct QuietArrival;

/// Registers the trigger components.
pub(crate) fn register_trigger_components(world: &mut World) {
    world.register_serial::<Trigger>(TRIGGER_COMPONENT);
    world.register_serial::<TriggerDisabled>(TRIGGER_DISABLED);
    world.register_transient::<PlacedLogic>("placed_logic");
    world.register_transient::<QuietArrival>("quiet_arrival");
}

/// The logic in the trigger component's content form, for
/// [`mudwright_content::KindRegistry::register_component_logic`].
pub fn trigger_logic() -> ComponentLogic {
    ComponentLogic {
        fields: Schema::new(vec![
            Field::optional("condition", FieldType::Condition),
            Field::optional("enter", FieldType::Effects),
            Field::optional("exit", FieldType::Effects),
        ]),
        names: vec![(OTHER.to_owned(), Type::Entity)],
    }
}

fn number(v: &Value) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(n) => Some(n as f32),
        _ => None,
    }
}

/// The problems of a trigger component's shape in content, each with its byte offset.
pub(crate) fn check_trigger(what: &str, table: &Value) -> Vec<(usize, String)> {
    let at = |field: &str| table.get(field).map_or(table.span.start, |v| v.span.start);
    let positive = |field: &str| table.get(field).and_then(number).is_some_and(|n| n > 0.0);
    let mut out = Vec::new();
    let mut need = |field: &str, ok: bool, message: String| {
        if !ok {
            out.push((at(field), message));
        }
    };
    match table.get("shape").and_then(Value::as_str) {
        Some("box") => {
            let size = match table.get("size").map(|v| &v.kind) {
                Some(ValueKind::Array(items)) if items.len() == 3 => {
                    items.iter().all(|i| number(i).is_some_and(|n| n > 0.0))
                }
                _ => false,
            };
            need(
                "size",
                size,
                format!("{what}'s box trigger needs a `size` of three lengths above 0 m"),
            );
        }
        Some("sphere") => need(
            "radius",
            positive("radius"),
            format!("{what}'s sphere trigger needs a `radius` above 0 m"),
        ),
        Some("capsule") => {
            let radius = table.get("radius").and_then(number).unwrap_or(0.0);
            let height = table.get("height").and_then(number).unwrap_or(0.0);
            need(
                "height",
                radius > 0.0 && height >= 2.0 * radius,
                format!(
                    "{what}'s capsule trigger needs a `radius` above 0 m and a `height` of at least twice it"
                ),
            );
        }
        Some("asset") => out.extend(crate::water::check_asset_shape(
            what,
            TRIGGER_COMPONENT,
            table,
        )),
        _ => need(
            "shape",
            false,
            format!("{what}'s trigger needs a `shape`: `box`, `sphere`, `capsule`, or `asset`"),
        ),
    }
    out
}

/// The physics shape of a trigger: its primitive, or the volume parts of its model's
/// collision once that is loaded.
fn shape_of(t: &Trigger, loads: &CollisionLoads) -> VolumeShape {
    let shape = match t.shape.as_str() {
        "box" if t.size.min_element() > 0.0 => Shape::Box {
            half_extents: t.size * 0.5,
        },
        "sphere" if t.radius > 0.0 => Shape::Sphere { radius: t.radius },
        "capsule" if t.radius > 0.0 => Shape::Capsule {
            half_height: (t.height * 0.5 - t.radius).max(0.0),
            radius: t.radius,
        },
        "asset" => return loads.volume(&t.asset),
        _ => return VolumeShape::Invalid,
    };
    VolumeShape::Parts(vec![(Pose::IDENTITY, shape)])
}

/// An entity inside a trigger: its persistent ID, and whether the condition counted it when
/// its overlap started.
#[derive(Debug, Clone, Copy)]
struct Inside {
    id: u64,
    counted: bool,
}

/// An enabled trigger's sensor and who is inside it.
#[derive(Debug, Clone)]
pub(crate) struct TriggerState {
    /// Its persistent ID.
    id: u64,
    /// Its sensor; `None` if its shape is invalid, so it detects nothing.
    body: Option<BodyId>,
    /// The transform the sensor was placed at.
    written: Transform,
    /// Spawned or enabled since the last P5: everything inside then counts without an
    /// enter.
    fresh: bool,
    inside: BTreeMap<Entity, Inside>,
}

fn pose_of(t: &Transform) -> Pose {
    Pose {
        position: t.translation,
        rotation: t.rotation,
    }
}

/// Part of P1: adds a sensor for each trigger that spawned or was enabled, moves those whose
/// transform changed, and removes those of triggers that despawned or were disabled, which
/// forget who was inside without running anything. A trigger whose shape is the collision of
/// a model that is still loading spawns once it is loaded.
pub(crate) fn sync_triggers(
    world: &World,
    physics: &mut PhysicsWorld,
    triggers: &mut BTreeMap<Entity, TriggerState>,
    loads: &CollisionLoads,
) {
    let mut wanted: Vec<(u64, Entity, Transform)> = world
        .query::<(
            Entity,
            &Persistent,
            &Transform,
            &Trigger,
            Without<TriggerDisabled>,
        )>()
        .map(|(e, p, t, _, _)| (p.0, e, *t))
        .collect();
    wanted.sort_unstable_by_key(|(id, ..)| *id);
    let keep: BTreeSet<Entity> = wanted.iter().map(|(_, e, _)| *e).collect();
    triggers.retain(|e, s| {
        let kept = keep.contains(e);
        if !kept && let Some(body) = s.body {
            physics.remove_body(body);
        }
        kept
    });
    for (id, e, t) in wanted {
        if let Some(s) = triggers.get_mut(&e) {
            if s.written != t {
                if let Some(body) = s.body {
                    physics.set_pose(body, pose_of(&t));
                }
                s.written = t;
            }
            continue;
        }
        let shape = world
            .get::<Trigger>(e)
            .map_or(VolumeShape::Invalid, |tr| shape_of(&tr, loads));
        // Its model's collision is still loading: it spawns once that is loaded.
        if matches!(shape, VolumeShape::Loading) {
            continue;
        }
        let body = sensor(physics, id, e, &t, shape);
        triggers.insert(
            e,
            TriggerState {
                id,
                body,
                written: t,
                fresh: true,
                inside: BTreeMap::new(),
            },
        );
    }
}

/// The sensor of the trigger `id` at `t`; `None`, with a warning, if `shape` gives none.
fn sensor(
    physics: &mut PhysicsWorld,
    id: u64,
    e: Entity,
    t: &Transform,
    shape: VolumeShape,
) -> Option<BodyId> {
    let parts = match shape {
        VolumeShape::Parts(parts) => parts,
        VolumeShape::Loading | VolumeShape::Invalid => {
            log::warn!("the trigger {id:#x} has no valid shape; it detects nothing");
            return None;
        }
    };
    let desc = BodyDesc {
        kind: BodyKind::Static,
        pose: pose_of(t),
        parts,
        scale: t.scale,
        layer: Layer::TRIGGER,
        owner: Owner::Entity(e.to_bits()),
        mass: DEFAULT_MASS,
    };
    match physics.add_body(desc) {
        Ok(body) => Some(body),
        Err(err) => {
            log::warn!("the trigger {id:#x} detects nothing: {err}");
            None
        }
    }
}

/// Gives each trigger whose shape is the collision asset `asset` a new sensor of its
/// hot-reloaded shape (ENG-PHYS, Hot reload). Who is inside stays, so the next P5 sends
/// enter and exit against the new shape.
pub(crate) fn reshape_triggers(
    world: &World,
    physics: &mut PhysicsWorld,
    triggers: &mut BTreeMap<Entity, TriggerState>,
    loads: &CollisionLoads,
    asset: AssetId,
) {
    for (&e, s) in triggers.iter_mut() {
        let Some(t) = world.get::<Trigger>(e) else {
            continue;
        };
        if t.shape != "asset" || volume_asset(&t.asset) != Some(asset) {
            continue;
        }
        if let Some(body) = s.body.take() {
            physics.remove_body(body);
        }
        s.body = sensor(physics, s.id, e, &s.written, shape_of(&t, loads));
    }
}

/// Whether the trigger's condition counts the entity `id`: the player if it has none.
fn counts(
    world: &World,
    logic: Option<&EntityLogic>,
    fns: Option<&LogicFns>,
    entity: Entity,
    id: u64,
) -> bool {
    match logic.and_then(|l| l.condition("trigger.condition")) {
        None => world.has::<Player>(entity),
        Some(c) => fns.is_some_and(|fns| {
            let bound = [(OTHER.to_owned(), RunValue::Entity(id))];
            eval(&c.tree, &WorldEnv::bound(world, fns, &bound)) == RunValue::Bool(true)
        }),
    }
}

/// The effects of a trigger's `enter` or `exit` list, naming the entity `id` as `other`.
fn effects_of(
    logic: Option<&EntityLogic>,
    fns: Option<&Rc<LogicFns>>,
    list: &str,
    id: u64,
) -> Vec<Effect> {
    match (logic, fns) {
        (Some(logic), Some(fns)) => content_effects_bound(
            &logic.source,
            logic.effects(list),
            fns,
            &[(OTHER.to_owned(), RunValue::Entity(id))],
        ),
        _ => Vec::new(),
    }
}

/// P5, Triggers: each enabled trigger compares the characters and loose objects its sensor
/// detects with those inside it. One that left runs exit if it was counted; one that came
/// in is counted by the condition, and runs enter unless the trigger is fresh or the entity
/// arrived quietly. The effects are queued in order of the trigger's persistent ID, then the
/// entity's.
pub(crate) fn detect_triggers(world: &mut World, cx: &mut Context<'_>) {
    let quiet: BTreeSet<Entity> = world
        .query::<(Entity, &QuietArrival)>()
        .map(|(e, _)| e)
        .collect();
    // A loose object whose collision is still loading arrives once its body does.
    for &e in &quiet {
        if !crate::physics::waits_for_body(world, e) {
            world.remove::<QuietArrival>(e);
        }
    }
    let (mut triggers, detected) = {
        let Some(mut physics) = world.try_resource_mut::<Physics>() else {
            return;
        };
        let triggers = std::mem::take(&mut physics.triggers);
        let detected: Vec<Vec<Entity>> = triggers
            .values()
            .map(|s| {
                s.body
                    .map(|body| {
                        physics
                            .world
                            .detected(body)
                            .into_iter()
                            .filter_map(|(_, owner)| match owner {
                                Owner::Entity(bits) => Some(Entity::from_bits(bits)),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect();
        (triggers, detected)
    };
    let fns = world.try_resource::<SharedLogic>().map(|l| l.0.clone());
    let mut fired: Vec<(u64, u64, Vec<Effect>)> = Vec::new();
    for ((&trigger, s), now) in triggers.iter_mut().zip(detected) {
        let logic = world.get::<PlacedLogic>(trigger).map(|l| l.0.clone());
        let logic = logic.as_deref();
        let now: BTreeMap<Entity, u64> = now
            .into_iter()
            .filter_map(|e| Some((e, world.get::<Persistent>(e)?.0)))
            .collect();
        let left: Vec<Entity> = s
            .inside
            .keys()
            .filter(|e| !now.contains_key(e))
            .copied()
            .collect();
        for e in left {
            if let Some(inside) = s.inside.remove(&e)
                && inside.counted
            {
                let exit = effects_of(logic, fns.as_ref(), "trigger.exit", inside.id);
                fired.push((s.id, inside.id, exit));
            }
        }
        for (e, id) in now {
            if s.inside.contains_key(&e) {
                continue;
            }
            let counted = counts(world, logic, fns.as_deref(), e, id);
            s.inside.insert(e, Inside { id, counted });
            if counted && !s.fresh && !quiet.contains(&e) {
                let enter = effects_of(logic, fns.as_ref(), "trigger.enter", id);
                fired.push((s.id, id, enter));
            }
        }
        s.fresh = false;
    }
    if let Some(mut physics) = world.try_resource_mut::<Physics>() {
        physics.triggers = triggers;
    }
    fired.sort_by_key(|(trigger, entity, _)| (*trigger, *entity));
    for effect in fired.into_iter().flat_map(|(_, _, list)| list) {
        queue_effect(world, cx, effect);
    }
}

/// Registers the trigger effects for content: `enable_trigger(entity)` and
/// `disable_trigger(entity)`, which set the trigger's saved disabled state.
pub fn register_trigger_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    logic.effect(ENABLE_TRIGGER, vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx: &mut EffectCx<'_, '_>| {
        if let Some(id) = args.first().and_then(id_of) {
            remove(cx, id, TRIGGER_DISABLED);
        }
    }));
    logic.effect(DISABLE_TRIGGER, vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx: &mut EffectCx<'_, '_>| {
        if let Some(id) = args.first().and_then(id_of) {
            write(cx, id, TRIGGER_DISABLED, TriggerDisabled {}.to_value());
        }
    }));
}

#[cfg(test)]
mod tests;
