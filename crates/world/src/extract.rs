//! Render-extract for mesh instances (ENG-REN, Render API): entities with a [`Model`] become
//! mesh instances in render's retained scene, driven by change and removal detection, so an
//! entity that doesn't change costs no extraction work (ENG-REN-027). Moving entities are
//! drawn between their previous and current world transforms by the frame's interpolation
//! factor; a teleported entity is drawn at its current transform (ENG-ARCH-021). An
//! animator's tick poses go to its instance whenever a tick changes them (ENG-REN-059).
//! An NPC's activity props ([`ActivityProps`]) have no entity of their own: each is an
//! instance drawn at its NPC's drawn transform and at its socket, blended between its last two
//! tick transforms, once [`PropModels`] has its mesh.
//!
//! An equipped item attached to its carrier (ENG-ANIM, Worn items) is drawn at its socket if
//! it is rigid, and as a worn mesh of its carrier's instance if it is skinned and sits on its
//! carrier, using the carrier's skeleton and poses (ENG-REN-028); otherwise it waits for the
//! worn system to place it and isn't drawn. A carried item isn't drawn. Each frame looks again
//! at the attached items it drew or hid, whose form also changes with their carrier's instance.
//!
//! Render's [`Scene`] is a world resource here; the main loop sets its interpolation factor
//! before the render-extract phase and takes the scene for preparation after it.

use std::collections::HashMap;
use std::sync::Arc;

use mudwright_core::math::{Affine3A, Vec3};
use mudwright_ecs::{
    Changed, Context, Entity, Phase, PreviousTransform, Removals, ScheduleBuilder,
    TRANSFORM_PROPAGATION_LATE, Teleported, Transform, With, World, WorldTransform,
};
use mudwright_render::{InstanceHandle, MaterialHandle, MeshHandle, MeshInstance, Scene};

use crate::animation::{ActivityProps, Attached, OnCarrier, TickPose};
use crate::models::carried;
use crate::stream::Streaming;

/// The render-extract system that keeps mesh instances in step with their entities.
pub const EXTRACT_MODELS: &str = "extract_models";

/// What an entity draws: a mesh with its materials. Transient, since render's handles live
/// only for the run; the world layer attaches it once the mesh is loaded (ENG-WORLD,
/// Run-time spawns).
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// The mesh it draws.
    pub mesh: MeshHandle,
    /// The material of each primitive, as [`MeshInstance::materials`].
    pub materials: Arc<[MaterialHandle]>,
    /// Its own maximum draw distance in meters, instead of the default.
    pub max_draw_distance: Option<f32>,
    /// Whether it casts shadows.
    pub casts_shadows: bool,
    /// Whether it is skinned.
    pub skinned: bool,
    /// The primitives of its mesh that no pass draws, by index.
    pub hidden: Arc<[u16]>,
}

impl Model {
    /// A model of `mesh` with its default materials, casting shadows.
    pub fn new(mesh: MeshHandle) -> Self {
        Self {
            mesh,
            materials: Arc::from([]),
            max_draw_distance: None,
            casts_shadows: true,
            skinned: false,
            hidden: Arc::from([]),
        }
    }

    fn instance(&self, transform: Affine3A, wears: Option<InstanceHandle>) -> MeshInstance {
        MeshInstance {
            mesh: self.mesh,
            transform,
            max_draw_distance: self.max_draw_distance,
            casts_shadows: self.casts_shadows,
            skinned: self.skinned,
            wears,
            hidden: self.hidden.clone(),
            materials: self.materials.clone(),
        }
    }
}

/// The models of the meshes that activity props draw, by asset path, a world resource. The
/// world layer's models keep it; a prop whose mesh isn't in it yet isn't drawn.
#[derive(Debug, Default)]
pub struct PropModels(pub HashMap<Arc<str>, Model>);

/// The mesh instances render-extract keeps for entities, a world resource.
#[derive(Debug, Default)]
pub struct Extracted {
    instances: HashMap<Entity, InstanceHandle>,
    /// The instances of each NPC's activity props, with their meshes' asset paths.
    props: HashMap<Entity, Vec<(Arc<str>, InstanceHandle)>>,
    /// Entities drawn between two different transforms, extracted again every frame.
    moving: Vec<Entity>,
    /// Attached and carried entities with models, each with its form when last extracted,
    /// which each frame compares with its form now.
    attached: HashMap<Entity, Form>,
    visited: usize,
}

/// How an entity with a model is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// As an instance of its own.
    Own,
    /// As a worn mesh of its carrier's instance.
    Worn(InstanceHandle),
    /// Not at all.
    Hidden,
}

impl Extracted {
    /// The entity's mesh instance.
    pub fn instance(&self, entity: Entity) -> Option<InstanceHandle> {
        self.instances.get(&entity).copied()
    }

    /// The instances of an NPC's activity props.
    pub fn props(&self, entity: Entity) -> Vec<InstanceHandle> {
        self.props
            .get(&entity)
            .map(|p| p.iter().map(|(_, h)| *h).collect())
            .unwrap_or_default()
    }

    /// The number of entities the last run looked at: a test hook for ENG-REN-027.
    pub fn visited_last(&self) -> usize {
        self.visited
    }
}

/// Registers [`Model`], the [`Extracted`] and [`PropModels`] resources, and an empty [`Scene`]
/// resource if the world has none.
pub fn register_extract(world: &mut World) {
    world.register_transient::<Model>("model");
    world.insert_resource(Extracted::default());
    world.insert_resource(PropModels::default());
    if !world.contains_resource::<Scene>() {
        world.insert_resource(Scene::new());
    }
}

/// Adds [`EXTRACT_MODELS`] to the render-extract phase, after the late transform propagation.
pub fn add_extract_systems(builder: &mut ScheduleBuilder) {
    builder
        .add(Phase::RenderExtract, EXTRACT_MODELS, extract_models)
        .after(TRANSFORM_PROPAGATION_LATE)
        .reads_removals::<Model>()
        .reads_removals::<WorldTransform>();
}

/// `a` blended toward `b` by `t`: translations and scales linearly, rotations along the
/// shortest arc.
pub fn interpolate(a: &Transform, b: &Transform, t: f32) -> Transform {
    Transform {
        translation: a.translation.lerp(b.translation, t),
        rotation: a.rotation.slerp(b.rotation, t),
        scale: a.scale + (b.scale - a.scale) * t,
    }
}

/// An entity's world transform as this frame draws it: between its previous and current
/// world transforms by the interpolation factor, or its current one if it was teleported.
pub(crate) fn drawn(world: &World, e: Entity, factor: f32) -> Option<Transform> {
    let current = world.get::<WorldTransform>(e)?.get();
    let previous = world
        .get::<PreviousTransform>(e)
        .map_or(current, |p| p.get());
    Some(if previous == current || world.has::<Teleported>(e) {
        current
    } else {
        interpolate(&previous, &current, factor)
    })
}

pub(crate) fn affine(t: &Transform) -> Affine3A {
    Affine3A::from_scale_rotation_translation(Vec3::splat(t.scale), t.rotation, t.translation)
}

fn extract_models(world: &mut World, cx: &mut Context<'_>) {
    let mut extracted = std::mem::take(&mut *world.resource_mut::<Extracted>());
    let mut scene = world.resource_mut::<Scene>();
    let factor = scene.interpolation;

    // Removed models and entities without a world presence lose their instances.
    let mut gone = Vec::new();
    let mut overflow = false;
    for removals in [
        cx.removed::<Model>(world),
        cx.removed::<WorldTransform>(world),
    ] {
        match removals {
            Removals::Entities(list) => gone.extend(list),
            Removals::Overflow => overflow = true,
        }
    }
    if overflow {
        gone.extend(extracted.instances.keys().copied());
    }
    for e in gone {
        if !world.has::<Model>(e) || !world.has::<WorldTransform>(e) {
            extracted.attached.remove(&e);
            if let Some(h) = extracted.instances.remove(&e) {
                scene.remove_instance(h);
            }
        }
    }

    // The entities to extract: changed models and transforms, and those still moving.
    let mut dirty = std::mem::take(&mut extracted.moving);
    dirty.extend(
        world
            .query::<(Entity, &Model, Changed<Model>, With<WorldTransform>)>()
            .map(|(e, ..)| e),
    );
    dirty.extend(
        world
            .query::<(
                Entity,
                &WorldTransform,
                Changed<WorldTransform>,
                With<Model>,
            )>()
            .map(|(e, ..)| e),
    );
    dirty.extend(
        world
            .query::<(
                Entity,
                &PreviousTransform,
                Changed<PreviousTransform>,
                With<Model>,
            )>()
            .map(|(e, ..)| e),
    );
    let worn = world.registry().id_of::<Attached>().is_some();
    if worn {
        dirty.extend(
            world
                .query::<(Entity, &Attached, Changed<Attached>, With<Model>)>()
                .map(|(e, ..)| e),
        );
    }
    dirty.sort_unstable();
    dirty.dedup();
    extracted.visited = dirty.len();

    // The tick poses changed since the last frame, and those of instances added in this one,
    // in a world with animation.
    let animated = world.registry().id_of::<TickPose>().is_some();
    let mut posed: Vec<Entity> = if animated {
        world
            .query::<(Entity, &TickPose, Changed<TickPose>, With<Model>)>()
            .map(|(e, ..)| e)
            .collect()
    } else {
        Vec::new()
    };

    let mut x = Extraction {
        world,
        scene: &mut scene,
        extracted: &mut extracted,
        streaming: world.try_resource::<Streaming>(),
        worn,
        factor,
        animated,
        posed: &mut posed,
    };
    for e in dirty {
        x.extract(e);
    }
    // Attached items whose form changed, as with their carrier's instance in this frame.
    let changed: Vec<Entity> = x
        .extracted
        .attached
        .iter()
        .filter(|&(&e, &was)| x.form(e) != Some(was))
        .map(|(&e, _)| e)
        .collect();
    if !changed.is_empty() {
        for e in changed {
            x.extract(e);
        }
        x.extracted.moving.sort_unstable();
        x.extracted.moving.dedup();
    }
    drop(x);
    for e in posed {
        if let (Some(&h), Some(poses)) = (extracted.instances.get(&e), world.get::<TickPose>(e)) {
            scene.set_poses(h, poses.0.clone());
        }
    }
    extract_props(world, &mut scene, &mut extracted, factor);
    drop(scene);
    *world.resource_mut::<Extracted>() = extracted;
}

/// One frame's extraction of entities with models.
struct Extraction<'a, 'w> {
    world: &'w World,
    scene: &'a mut Scene,
    extracted: &'a mut Extracted,
    streaming: Option<std::cell::Ref<'w, Streaming>>,
    /// Whether the world has worn items.
    worn: bool,
    factor: f32,
    animated: bool,
    posed: &'a mut Vec<Entity>,
}

impl Extraction<'_, '_> {
    /// How an entity is drawn now; `None` without a model or a world transform.
    fn form(&self, e: Entity) -> Option<Form> {
        let model = self.world.get::<Model>(e)?;
        if !self.world.has::<WorldTransform>(e) {
            return None;
        }
        if !self.worn {
            return Some(Form::Own);
        }
        if !self.world.has::<Attached>(e) {
            let held = self
                .streaming
                .as_ref()
                .is_some_and(|s| carried(self.world, s, e));
            return Some(if held { Form::Hidden } else { Form::Own });
        }
        Some(match (self.world.has::<OnCarrier>(e), model.skinned) {
            (true, true) => self
                .world
                .parent(e)
                .and_then(|c| self.extracted.instance(c))
                .map_or(Form::Hidden, Form::Worn),
            (false, false) => Form::Own,
            _ => Form::Hidden,
        })
    }

    /// Adds, updates, or removes an entity's instance as its form and transform say.
    fn extract(&mut self, e: Entity) {
        let Some(form) = self.form(e) else {
            self.extracted.attached.remove(&e);
            return;
        };
        let attached = self.worn && self.world.has::<Attached>(e);
        if attached || form != Form::Own {
            self.extracted.attached.insert(e, form);
        } else {
            self.extracted.attached.remove(&e);
        }
        let wears = match form {
            Form::Own => None,
            Form::Worn(h) => Some(h),
            Form::Hidden => {
                if let Some(h) = self.extracted.instances.remove(&e) {
                    self.scene.remove_instance(h);
                }
                return;
            }
        };
        let (Some(model), Some(current)) = (
            self.world.get::<Model>(e),
            self.world.get::<WorldTransform>(e),
        ) else {
            return;
        };
        let current = current.get();
        let previous = self
            .world
            .get::<PreviousTransform>(e)
            .map_or(current, |p| p.get());
        let teleported = self.world.has::<Teleported>(e);
        let moving = !teleported && previous != current;
        let drawn = if moving {
            interpolate(&previous, &current, self.factor)
        } else {
            current
        };
        let desc = model.instance(affine(&drawn), wears);
        let h = match self.extracted.instances.get(&e) {
            Some(&h) => {
                if self.scene.instance(h) != Some(&desc) {
                    self.scene.update_instance(h, desc);
                }
                h
            }
            None => {
                let h = self.scene.add_instance(desc);
                self.extracted.instances.insert(e, h);
                if self.animated {
                    self.posed.push(e);
                }
                h
            }
        };
        if teleported {
            self.scene.teleport_instance(h);
        }
        if moving {
            self.extracted.moving.push(e);
        }
    }
}

/// Keeps the instances of activity props in step with their NPCs: each held prop whose mesh
/// has a model is drawn at its NPC's drawn transform and its socket, blended between its last
/// two tick transforms, or at its current one if the NPC was teleported. A new instance is
/// teleported, so it doesn't appear on its way from somewhere else. Props let go of, and those
/// of NPCs without a world presence, lose their instances.
fn extract_props(world: &World, scene: &mut Scene, extracted: &mut Extracted, factor: f32) {
    if world.registry().id_of::<ActivityProps>().is_none() {
        return;
    }
    let gone: Vec<Entity> = extracted
        .props
        .keys()
        .copied()
        .filter(|&e| !world.has::<ActivityProps>(e) || !world.has::<WorldTransform>(e))
        .collect();
    for e in gone {
        for (_, h) in extracted.props.remove(&e).unwrap_or_default() {
            scene.remove_instance(h);
        }
    }
    let holders: Vec<Entity> = world
        .query::<(Entity, &ActivityProps, With<WorldTransform>)>()
        .map(|(e, ..)| e)
        .collect();
    let models = world.try_resource::<PropModels>();
    for e in holders {
        let (Some(props), Some(at)) = (world.get::<ActivityProps>(e), drawn(world, e, factor))
        else {
            continue;
        };
        let teleported = world.has::<Teleported>(e);
        let mut old = extracted.props.remove(&e).unwrap_or_default();
        let mut new = Vec::with_capacity(props.0.len());
        for p in &props.0 {
            let Some(model) = models.as_ref().and_then(|m| m.0.get(&p.mesh)) else {
                continue;
            };
            let local = if teleported {
                p.transform
            } else {
                interpolate(&p.previous, &p.transform, factor)
            };
            let desc = model.instance(affine(&at) * affine(&local), None);
            let kept = old
                .iter()
                .position(|(mesh, _)| *mesh == p.mesh)
                .map(|i| old.swap_remove(i).1);
            let h = match kept {
                Some(h) => {
                    if scene.instance(h) != Some(&desc) {
                        scene.update_instance(h, desc);
                    }
                    if teleported {
                        scene.teleport_instance(h);
                    }
                    h
                }
                None => {
                    let h = scene.add_instance(desc);
                    scene.teleport_instance(h);
                    h
                }
            };
            new.push((Arc::clone(&p.mesh), h));
        }
        for (_, h) in old {
            scene.remove_instance(h);
        }
        if !new.is_empty() {
            extracted.props.insert(e, new);
        }
    }
}

#[cfg(test)]
mod tests;
