//! The hierarchy, the engine's transform components, and transform propagation (ENG-CORE,
//! Hierarchy).

use std::collections::HashSet;

use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3};

use crate::removal::Removals;
use crate::schedule::{
    Context, Phase, ScheduleBuilder, TRANSFORM_PROPAGATION, TRANSFORM_PROPAGATION_LATE,
};
use crate::{Entity, World};

/// A translation, a rotation, and a uniform scale: an entity's local transform relative to
/// its parent, as its `Transform` component.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    /// The translation.
    pub translation: Vec3,
    /// The rotation.
    pub rotation: Quat,
    /// The uniform scale.
    pub scale: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    /// The identity transform.
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: 1.0,
    };

    /// A pure translation.
    pub fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    /// This transform followed by `child`'s: `child` expressed in this transform's parent
    /// space.
    pub fn compose(&self, child: &Self) -> Self {
        Self {
            translation: self.translation + self.rotation * (child.translation * self.scale),
            rotation: (self.rotation * child.rotation).normalize(),
            scale: self.scale * child.scale,
        }
    }
}

/// An entity's world transform, computed by propagation. Current only after a pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldTransform(pub(crate) Transform);

impl WorldTransform {
    /// The world transform.
    pub fn get(&self) -> Transform {
        self.0
    }
}

/// An entity's world transform as the previous-transform copy last saw it, for interpolation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviousTransform(pub(crate) Transform);

impl PreviousTransform {
    /// The previous world transform.
    pub fn get(&self) -> Transform {
        self.0
    }
}

/// The teleported mark (ENG-CORE, Hierarchy): draw the entity at its current transform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Teleported(());

/// The runtime ID of an entity's parent. Changed only by the hierarchy operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parent(pub(crate) Entity);

impl Parent {
    /// The parent entity.
    pub fn get(&self) -> Entity {
        self.0
    }
}

/// An entity's children, in the order they were attached. Changed only by the hierarchy
/// operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Children(pub(crate) Vec<Entity>);

impl Children {
    /// The children, in attach order.
    pub fn as_slice(&self) -> &[Entity] {
        &self.0
    }
}

/// Propagation's own change-detection state: the last-run epoch both passes share, and its
/// cursors into the `Transform` and `Parent` removal logs.
#[derive(Debug, Default)]
pub(crate) struct Propagation {
    pub(crate) seen: u64,
    pub(crate) transform_removals: usize,
    pub(crate) parent_removals: usize,
    pub(crate) last_count: usize,
}

impl mudwright_core::serial::Serial for Transform {
    fn field_type() -> mudwright_core::serial::FieldType {
        use mudwright_core::serial::FieldType as F;
        F::Struct(vec![
            ("translation".to_owned(), F::Vec3),
            ("rotation".to_owned(), F::Quat),
            ("scale".to_owned(), F::F32),
        ])
    }
    fn to_value(&self) -> mudwright_core::serial::Value {
        use mudwright_core::serial::Value as V;
        V::Struct(vec![
            ("translation".to_owned(), V::Vec3(self.translation)),
            ("rotation".to_owned(), V::Quat(self.rotation)),
            ("scale".to_owned(), V::F32(self.scale)),
        ])
    }
    fn from_value(value: &mudwright_core::serial::Value) -> Option<Self> {
        use mudwright_core::serial::Value as V;
        match (
            value.field("translation")?,
            value.field("rotation")?,
            value.field("scale")?,
        ) {
            (V::Vec3(t), V::Quat(r), V::F32(s)) => Some(Self {
                translation: *t,
                rotation: *r,
                scale: *s,
            }),
            _ => None,
        }
    }
    fn default_value() -> mudwright_core::serial::Value {
        Self::IDENTITY.to_value()
    }
}

/// Registers the engine components of the hierarchy and creates propagation's state.
pub(crate) fn register(world: &mut World) -> Propagation {
    // `Transform` is serializable (see the engine component table).
    world.register_serial::<Transform>("transform");
    world.register_transient::<WorldTransform>("world_transform");
    world.register_transient::<PreviousTransform>("previous_transform");
    world.register_transient::<Teleported>("teleported");
    world.register_transient::<Parent>("parent");
    world.register_transient::<Children>("children");
    let transform = world.registry().expect::<Transform>();
    let parent = world.registry().expect::<Parent>();
    Propagation {
        seen: 0,
        transform_removals: world.add_removal_consumer(transform),
        parent_removals: world.add_removal_consumer(parent),
        last_count: 0,
    }
}

/// Registers `transform_propagation` in the post-tick phase and `transform_propagation_late`
/// in the render-extract phase. The engine calls it after its other post-tick systems and
/// before its other render-extract systems.
pub fn add_transform_propagation(builder: &mut ScheduleBuilder) {
    builder
        .add(Phase::PostTick, TRANSFORM_PROPAGATION, propagation_system)
        .counts_toward(BudgetRow::EngineUpkeep);
    builder.add(
        Phase::RenderExtract,
        TRANSFORM_PROPAGATION_LATE,
        propagation_system,
    );
}

fn propagation_system(world: &mut World, _: &mut Context<'_>) {
    world.propagate_transforms();
}

/// How a hierarchy operation reached the world: directly, or from a command buffer's flush.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    Direct,
    Buffer,
}

impl World {
    /// The entity's parent, if it has one.
    pub fn parent(&self, entity: Entity) -> Option<Entity> {
        self.storage::<Parent>().peek(entity).map(|p| p.0)
    }

    /// The entity's children, in attach order.
    pub fn children(&self, entity: Entity) -> Vec<Entity> {
        self.storage::<Children>()
            .peek(entity)
            .map(|c| c.0.clone())
            .unwrap_or_default()
    }

    /// The entity and all its descendants, the entity first and each parent before its
    /// children. Walks without recursion.
    pub(crate) fn subtree(&self, entity: Entity) -> Vec<Entity> {
        let children = self.storage::<Children>();
        let mut out = vec![entity];
        let mut next = 0;
        while let Some(&e) = out.get(next) {
            next += 1;
            if let Some(c) = children.peek(e) {
                out.extend(c.0.iter().copied());
            }
        }
        out
    }

    /// The composition of the `Transform`s of the entity's ancestors, without its own; an
    /// ancestor without one contributes the identity.
    pub(crate) fn ancestors_transform(&self, entity: Entity) -> Transform {
        let parents = self.storage::<Parent>();
        let transforms = self.storage::<Transform>();
        let mut chain = Vec::new();
        let mut at = parents.peek(entity).map(|p| p.0);
        while let Some(e) = at {
            if let Some(t) = transforms.peek(e) {
                chain.push(*t);
            }
            at = parents.peek(e).map(|p| p.0);
        }
        chain
            .iter()
            .rev()
            .fold(Transform::IDENTITY, |acc, t| acc.compose(t))
    }

    /// Marks the entity, if it has a `Transform`, and every descendant that has one.
    pub(crate) fn mark_teleported(&mut self, entity: Entity) {
        let marked: Vec<Entity> = {
            let transforms = self.storage::<Transform>();
            self.subtree(entity)
                .into_iter()
                .filter(|&e| transforms.contains(e))
                .collect()
        };
        let epoch = self.epoch();
        let storage = self.storage_mut::<Teleported>();
        for e in marked {
            storage.insert(e, Teleported(()), epoch);
        }
    }

    /// Runs after a `Transform` insert: a first insert creates `WorldTransform` and
    /// `PreviousTransform` from the ancestors and marks the entity (ENG-CORE-057).
    pub(crate) fn on_transform_inserted(&mut self, entity: Entity, first: bool) {
        if !first {
            return;
        }
        let own = *self
            .storage::<Transform>()
            .peek(entity)
            .unwrap_or_else(|| unreachable!("`Transform` was just inserted"));
        let world = self.ancestors_transform(entity).compose(&own);
        let epoch = self.epoch();
        self.storage_mut::<WorldTransform>()
            .insert(entity, WorldTransform(world), epoch);
        self.storage_mut::<PreviousTransform>()
            .insert(entity, PreviousTransform(world), epoch);
        self.mark_teleported(entity);
    }

    /// Runs after a `Transform` removal: removes the transforms that come with it.
    pub(crate) fn on_transform_removed(&mut self, entity: Entity) {
        self.remove_unchecked::<WorldTransform>(entity);
        self.remove_unchecked::<PreviousTransform>(entity);
        self.remove_unchecked::<Teleported>(entity);
    }

    /// Gives `child` the parent `parent`, at the end of its `Children`; re-parents it if it
    /// has a parent. Keeps its local transform and marks it as teleported. Re-parenting to
    /// the current parent does nothing; a despawned child or parent is skipped and logged at
    /// debug level.
    ///
    /// # Panics
    ///
    /// If the attach would make `child` its own ancestor, naming both entities
    /// (ENG-CORE-018).
    pub fn attach(&mut self, child: Entity, parent: Entity) {
        self.attach_via(child, parent, Via::Direct);
    }

    pub(crate) fn attach_via(&mut self, child: Entity, parent: Entity, via: Via) {
        if !self.is_alive(child) || !self.is_alive(parent) {
            log::debug!("attach of {child:?} to {parent:?} skipped: an entity is despawned");
            return;
        }
        if self.parent(child) == Some(parent) {
            return;
        }
        // Only the child itself, or an entity with children, can be an ancestor of `parent`.
        let mut at =
            (child == parent || self.storage::<Children>().contains(child)).then_some(parent);
        while let Some(e) = at {
            if e == child {
                let message = format!(
                    "attaching {child:?} to {parent:?} would make {child:?} its own ancestor"
                );
                match via {
                    Via::Direct => panic!("{message}"),
                    Via::Buffer => {
                        log::warn!("{message}; the buffered re-parent is skipped");
                        return;
                    }
                }
            }
            at = self.parent(e);
        }
        self.unlink(child);
        let epoch = self.epoch();
        self.storage_mut::<Parent>()
            .insert(child, Parent(parent), epoch);
        let children = self.storage_mut::<Children>();
        match children.modify(parent, epoch) {
            Some(list) => list.0.push(child),
            None => {
                children.insert(parent, Children(vec![child]), epoch);
            }
        }
        self.mark_teleported(child);
    }

    /// Removes the entity's parent; it keeps its world transform, computed now from its
    /// ancestors' `Transform`s, and isn't marked. If it has no `Transform`, its descendants
    /// lose the ancestors' contribution and are marked. Detaching an entity without a parent
    /// does nothing and is logged at debug level.
    pub fn detach(&mut self, entity: Entity) {
        if !self.is_alive(entity) {
            log::debug!("detach of {entity:?} skipped: the entity is despawned");
            return;
        }
        if self.parent(entity).is_none() {
            log::debug!("detach of {entity:?} did nothing: it has no parent");
            return;
        }
        let ancestors = self.ancestors_transform(entity);
        self.unlink(entity);
        let epoch = self.epoch();
        match self.storage_mut::<Transform>().modify(entity, epoch) {
            Some(own) => *own = ancestors.compose(own),
            None => {
                for child in self.children(entity) {
                    self.mark_teleported(child);
                }
            }
        }
    }

    /// Sets the entity's `Transform` and marks it and its descendants as teleported.
    ///
    /// # Panics
    ///
    /// If the entity has no `Transform`, naming it.
    pub fn teleport(&mut self, entity: Entity, transform: Transform) {
        if !self.is_alive(entity) {
            log::debug!("teleport of {entity:?} skipped: the entity is despawned");
            return;
        }
        let epoch = self.epoch();
        let Some(own) = self.storage_mut::<Transform>().modify(entity, epoch) else {
            panic!("teleport of {entity:?}, which has no `Transform`");
        };
        *own = transform;
        self.mark_teleported(entity);
    }

    /// Takes the entity out of its parent's `Children` and removes its `Parent`.
    pub(crate) fn unlink(&mut self, entity: Entity) {
        let Some(parent) = self.parent(entity) else {
            return;
        };
        self.remove_unchecked::<Parent>(entity);
        let epoch = self.epoch();
        let empty = match self.storage_mut::<Children>().modify(parent, epoch) {
            Some(list) => {
                list.0.retain(|&c| c != entity);
                list.0.is_empty()
            }
            None => false,
        };
        if empty {
            self.remove_unchecked::<Children>(parent);
        }
    }

    /// Copies every world transform as the previous transform, then clears every teleported
    /// mark. Runs before each tick (ENG-ARCH, Frame sequence).
    pub fn copy_previous_transforms(&mut self) {
        let epoch = self.epoch();
        let current: Vec<(Entity, Transform)> = {
            let worlds = self.storage::<WorldTransform>();
            worlds
                .entities()
                .iter()
                .filter_map(|&e| worlds.peek(e).map(|w| (e, w.0)))
                .collect()
        };
        let previous = self.storage_mut::<PreviousTransform>();
        for (e, t) in current {
            // Only a transform that moved is stamped, so change detection skips still
            // entities (ENG-REN-027).
            if previous.peek(e).is_none_or(|p| p.0 != t) {
                previous.insert(e, PreviousTransform(t), epoch);
            }
        }
        let marked = self.storage::<Teleported>().entities().to_vec();
        for e in marked {
            self.remove_unchecked::<Teleported>(e);
        }
    }

    /// The number of entities the last propagation pass recomputed: a test hook for
    /// ENG-CORE-034.
    pub fn propagated_last(&self) -> usize {
        self.propagation.last_count
    }

    /// One transform propagation pass: recomputes the world transforms of the entities whose
    /// `Transform` or `Parent` changed, was inserted, or was removed since either pass last
    /// ran, and of their descendants.
    pub(crate) fn propagate_transforms(&mut self) {
        let since = self.propagation.seen;
        let transform_id = self.registry().expect::<Transform>();
        let parent_id = self.registry().expect::<Parent>();
        let mut dirty: Vec<Entity> = Vec::new();
        let mut everything = false;
        for (id, consumer) in [
            (transform_id, self.propagation.transform_removals),
            (parent_id, self.propagation.parent_removals),
        ] {
            match self.read_removals(id, consumer) {
                Removals::Entities(es) => {
                    dirty.extend(es.into_iter().filter(|&e| self.is_alive(e)))
                }
                Removals::Overflow => everything = true,
            }
        }
        dirty.extend(self.changed_since::<Transform>(since, everything));
        dirty.extend(self.changed_since::<Parent>(since, everything));

        // Every dirty entity and its descendants. A walk stops at an entity already
        // collected, whose descendants were collected with it.
        let mut affected: HashSet<Entity> = HashSet::new();
        let mut order: Vec<Entity> = Vec::new();
        {
            let children = self.storage::<Children>();
            let mut stack = Vec::new();
            for d in dirty {
                stack.push(d);
                while let Some(e) = stack.pop() {
                    if affected.insert(e) {
                        order.push(e);
                        if let Some(c) = children.peek(e) {
                            stack.extend(c.0.iter().copied());
                        }
                    }
                }
            }
        }
        // Recompute from each topmost affected entity down, composing from its ancestors.
        let mut count = 0;
        let epoch = self.epoch();
        for &root in &order {
            if self.parent(root).is_some_and(|p| affected.contains(&p)) {
                continue;
            }
            let mut stack = vec![(root, self.ancestors_transform(root))];
            while let Some((e, above)) = stack.pop() {
                let own = self.storage::<Transform>().peek(e).map(|t| *t);
                let world = match own {
                    Some(t) => {
                        let world = above.compose(&t);
                        self.storage_mut::<WorldTransform>().insert(
                            e,
                            WorldTransform(world),
                            epoch,
                        );
                        count += 1;
                        world
                    }
                    None => above,
                };
                if let Some(children) = self.storage::<Children>().peek(e) {
                    stack.extend(children.0.iter().map(|&c| (c, world)));
                }
            }
        }
        self.propagation.seen = self.epoch();
        self.propagation.last_count = count;
    }
}

impl World {
    /// The entities whose `T` is stamped after `since`, or every entity with a `T`.
    fn changed_since<T: 'static>(&self, since: u64, everything: bool) -> Vec<Entity> {
        let storage = self.storage::<T>();
        storage
            .entities()
            .iter()
            .copied()
            .filter(|&e| everything || storage.stamp(e).is_some_and(|s| s > since))
            .collect()
    }
}
