//! Worn items (ENG-ANIM, Worn items): the wield mark, and the sockets that attached items sit
//! at. Every tick after the pose system, each live equipped item whose slot names the socket
//! it needs takes its transform, relative to its carrier, from that socket in the carrier's
//! tick pose, and is marked [`Attached`], which gives it world presence in worn form. Render-
//! extract interpolates that transform like any other.

use std::sync::Arc;

use mudwright_core::math::Mat4;
use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, Without, World};
use mudwright_render::{Bone, BonePose, Skeleton};

use super::playback::Animator;
use super::systems::{AnimatedSkeleton, Animation, TickPose};
use crate::equipment::Equipped;
use crate::stream::{Resolved, Streaming};

serial_struct! {
    /// The wield mark: an equipped item sits at its slot's wielded socket.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct Wielded {}
}

/// The wield mark's registered name.
pub(crate) const WIELDED: &str = "wielded";

/// Marks an equipped item attached to a socket of its carrier, which gives it world presence
/// in worn form. Transient; the worn system sets and clears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attached;

/// Where an equipped item of a slot sits on its carrier: the slot entry's sockets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotSockets {
    /// While it isn't wielded.
    pub stowed: Option<String>,
    /// While it is wielded.
    pub wielded: Option<String>,
}

/// An item entity to place: its carrier's entity and the socket it needs, if both exist.
type Placement = (Entity, Option<(Entity, String)>);

/// The worn system: places every live equipped item at its socket.
pub(super) fn worn(world: &mut World) {
    let items: Vec<Entity> = world
        .query::<(Entity, &Equipped)>()
        .map(|(e, _)| e)
        .collect();
    let placements = {
        let Some(s) = world.try_resource::<Streaming>() else {
            return;
        };
        placements(world, &s, items)
    };
    place(world, placements);
    let stale: Vec<Entity> = world
        .query::<(Entity, &Attached, Without<Equipped>)>()
        .map(|(e, ..)| e)
        .collect();
    for e in stale {
        world.remove::<Attached>(e);
    }
}

/// Each item's carrier and the socket its slot names for it, wielded or stowed.
fn placements(world: &World, s: &Streaming, items: Vec<Entity>) -> Vec<Placement> {
    items
        .into_iter()
        .map(|e| {
            let socket = world.get::<Equipped>(e).and_then(|eq| {
                let sockets = s.definitions().slot_sockets(&eq.slot)?;
                if world.has::<Wielded>(e) {
                    sockets.wielded.clone()
                } else {
                    sockets.stowed.clone()
                }
            });
            (e, world.parent(e).zip(socket))
        })
        .collect()
}

/// Sets each item's transform from its socket and marks it attached; one without a socket,
/// or whose carrier has no skeleton, isn't shown.
fn place(world: &mut World, placements: Vec<Placement>) {
    let mut placed = Vec::with_capacity(placements.len());
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        for (item, at) in placements {
            let t = at
                .and_then(|(carrier, socket)| socket_transform(world, &mut anim, carrier, &socket));
            placed.push((item, t));
        }
    }
    for (item, t) in placed {
        match t {
            Some(t) if world.has::<Attached>(item) => {
                if let Some(mut own) = world.get_mut::<Transform>(item)
                    && *own != t
                {
                    *own = t;
                }
            }
            // Newly attached: it appears at the socket, not on its way from the carrier.
            Some(t) if world.has::<Transform>(item) => {
                world.insert(item, Attached);
                world.teleport(item, t);
            }
            _ => {
                if world.has::<Attached>(item) {
                    world.remove::<Attached>(item);
                }
            }
        }
    }
}

/// The transform of socket `name` relative to `carrier` in its current tick pose, or in the
/// bind pose before it has one. Its clip set's socket of that name wins over its skeleton's.
/// A socket that neither has sits at the skeleton's root, with one warning per skeleton and
/// socket. `None` if the carrier has no skeleton.
pub(super) fn socket_transform(
    world: &World,
    anim: &mut Animation,
    carrier: Entity,
    name: &str,
) -> Option<Transform> {
    let skeleton = world.get::<AnimatedSkeleton>(carrier)?;
    let skeleton: &Skeleton = &skeleton.0;
    let set = world
        .get::<Animator>(carrier)
        .and_then(|a| anim.clip_set(&a.clip_set).cloned());
    let socket = set
        .as_deref()
        .and_then(|s| s.sockets.iter().find(|k| k.name == name))
        .or_else(|| skeleton.sockets.iter().find(|k| k.name == name));
    let pose = world.get::<TickPose>(carrier);
    let pose: &[BonePose] = pose
        .as_ref()
        .map(|p| &p.0.current[..])
        .filter(|p| p.len() == skeleton.bones.len())
        .unwrap_or(&[]);
    let found = socket.and_then(|s| {
        let bone = skeleton.bones.iter().position(|b| b.name == s.bone)?;
        Some(
            global(&skeleton.bones, pose, bone)
                * Mat4::from_rotation_translation(s.rotation, s.translation),
        )
    });
    let m = match found {
        Some(m) => m,
        None => {
            if anim
                .socket_warnings
                .insert((Arc::clone(&skeleton.mesh), name.to_owned()))
            {
                log::warn!(
                    "the skeleton of {} has no socket `{name}`; items there sit at its root",
                    skeleton.mesh
                );
            }
            if skeleton.bones.is_empty() {
                Mat4::IDENTITY
            } else {
                global(&skeleton.bones, pose, 0)
            }
        }
    };
    let (scale, rotation, translation) = m.to_scale_rotation_translation();
    Some(Transform {
        translation,
        rotation,
        scale: scale.x,
    })
}

/// A bone's transform in mesh space under a pose, as [`mudwright_render::bone_globals`]
/// computes it, from its chain of parents only.
fn global(bones: &[Bone], pose: &[BonePose], bone: usize) -> Mat4 {
    let mut m = Mat4::IDENTITY;
    let mut at = Some(bone);
    while let Some(i) = at {
        let Some(b) = bones.get(i) else {
            break;
        };
        let local = pose.get(i).copied().unwrap_or(BonePose::bind(b)).matrix();
        m = local * m;
        at = b.parent.map(usize::from).filter(|&p| p < i);
    }
    m
}

impl Streaming {
    /// Whether an item has the wield mark.
    pub fn is_wielded(&self, world: &World, id: u64) -> bool {
        match self.resolve(id) {
            Resolved::Live(e) => world.has::<Wielded>(e),
            Resolved::NotLoaded => self.stored_component(id, WIELDED).is_some(),
            _ => false,
        }
    }

    /// The socket an item's slot names for it while wielded.
    fn wielded_socket(&self, world: &World, id: u64) -> Option<String> {
        let slot = self.equipped_slot(world, id)?;
        self.definitions().slot_sockets(&slot)?.wielded.clone()
    }

    /// Puts the wield mark on an item or takes it off.
    pub(crate) fn set_wield_mark(&mut self, world: &mut World, id: u64, on: bool) {
        match (self.resolve(id), on) {
            (Resolved::Live(e), true) => {
                world.insert(e, Wielded {});
            }
            (Resolved::Live(e), false) => {
                world.remove::<Wielded>(e);
            }
            (Resolved::NotLoaded, true) => {
                if let Err(e) = self.set_stored_component(id, WIELDED, Wielded {}.to_value()) {
                    log::warn!("{e}");
                }
            }
            (Resolved::NotLoaded, false) if self.stored_component(id, WIELDED).is_some() => {
                self.remove_stored_component(id, WIELDED);
            }
            _ => {}
        }
    }

    /// Marks an equipped item wielded, so it sits at its slot's wielded socket; another item
    /// of its carrier wielded at that socket is stowed. Both move in this tick. An error,
    /// changing nothing, if it isn't equipped or its slot has no wielded socket.
    pub fn wield(&mut self, world: &mut World, item: u64) -> Result<(), String> {
        let name = self.item_entry(item).unwrap_or_default();
        let slot = self
            .equipped_slot(world, item)
            .ok_or_else(|| format!("the stack {item:#x} (`{name}`) isn't equipped"))?;
        let socket = self.wielded_socket(world, item).ok_or_else(|| {
            format!("the slot `{slot}` of the stack {item:#x} (`{name}`) has no wielded socket")
        })?;
        let carrier = self.carrier_of(item);
        for other in carrier.map(|c| self.carried_items(c)).unwrap_or_default() {
            if other != item
                && self.is_wielded(world, other)
                && self.wielded_socket(world, other).as_deref() == Some(socket.as_str())
            {
                self.set_wield_mark(world, other, false);
            }
        }
        self.set_wield_mark(world, item, true);
        self.place_now(world, carrier);
        Ok(())
    }

    /// Takes an item's wield mark off, so it sits at its stowed socket from this tick.
    pub fn stow(&mut self, world: &mut World, item: u64) {
        self.set_wield_mark(world, item, false);
        let carrier = self.carrier_of(item);
        self.place_now(world, carrier);
    }

    /// Places a live carrier's equipped items now, rather than at the next worn system.
    fn place_now(&self, world: &mut World, carrier: Option<u64>) {
        let Some(Resolved::Live(_)) = carrier.map(|c| self.resolve(c)) else {
            return;
        };
        let items: Vec<Entity> = carrier
            .map(|c| self.carried_items(c))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| match self.resolve(id) {
                Resolved::Live(e) if world.has::<Equipped>(e) => Some(e),
                _ => None,
            })
            .collect();
        let placements = placements(world, self, items);
        place(world, placements);
    }

    /// Takes the wield mark off an item that has no equipped mark, returning the warning
    /// that names it (ENG-ANIM, Worn items).
    pub(crate) fn unwield_unequipped(&mut self, world: &mut World, id: u64) -> Option<String> {
        if !self.is_wielded(world, id) || self.equipped_slot(world, id).is_some() {
            return None;
        }
        self.set_wield_mark(world, id, false);
        let item = self.item_entry(id).unwrap_or_default();
        Some(format!(
            "the item `{item}` ({id:#x}) is no longer wielded: it isn't equipped"
        ))
    }
}
