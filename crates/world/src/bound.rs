//! Leaving the bound (ENG-WORLD, Leaving the bound): the player returns to their last safe
//! position, and anything else that leaves the region's bound is despawned, a persistent
//! entity for good.

use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World, WorldTransform};

use crate::bounds::BOUND;
use crate::stream::{Persistent, Streaming};

/// A game's out-of-bounds hook: called for every entity that leaves the bound, the player
/// first, and returns whether it handled the case.
pub type OutOfBoundsHook = Box<dyn FnMut(&mut World, Entity) -> bool>;

/// The bound check and the player's last safe position.
pub struct BoundCheck {
    last_safe: Vec3,
    hook: Option<OutOfBoundsHook>,
}

impl Default for BoundCheck {
    fn default() -> Self {
        Self::new()
    }
}

fn outside(p: Vec3) -> bool {
    p.abs().max_element() > BOUND
}

fn is_descendant(world: &World, mut e: Entity, of: Entity) -> bool {
    while let Some(p) = world.parent(e) {
        if p == of {
            return true;
        }
        e = p;
    }
    false
}

impl BoundCheck {
    /// A check with the origin as the safe position until the first sample.
    pub fn new() -> Self {
        Self {
            last_safe: Vec3::ZERO,
            hook: None,
        }
    }

    /// Registers the game's hook, at startup.
    pub fn set_hook(&mut self, hook: OutOfBoundsHook) {
        self.hook = Some(hook);
    }

    /// The once-a-second sample of the player's position: kept while they stand on the
    /// ground.
    pub fn sample(&mut self, position: Vec3, on_ground: bool) {
        if on_ground && !outside(position) {
            self.last_safe = position;
        }
    }

    /// The spawn or arrival position after a load, a teleport, or a region crossing.
    pub fn arrived(&mut self, position: Vec3) {
        self.last_safe = position;
    }

    /// The player's last safe position.
    pub fn last_safe(&self) -> Vec3 {
        self.last_safe
    }

    fn handled(&mut self, world: &mut World, e: Entity) -> bool {
        self.hook.as_mut().is_some_and(|h| h(world, e))
    }

    /// Runs the check in the post-tick phase: the player first, then every other entity
    /// whose world transform lies outside the bound. Returns the warnings it logged.
    pub fn check(
        &mut self,
        world: &mut World,
        streaming: &mut Streaming,
        player: Entity,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        // A root's transform is its world transform; a child's comes from propagation.
        let roots = world
            .query::<(Entity, &Transform)>()
            .filter(|(e, t)| world.parent(*e).is_none() && outside(t.translation))
            .map(|(e, _)| e);
        let children = world
            .query::<(Entity, &WorldTransform)>()
            .filter(|(e, t)| world.parent(*e).is_some() && outside(t.get().translation))
            .map(|(e, _)| e);
        let mut out: Vec<Entity> = roots.chain(children).collect();
        // A rider on a mount that leaves: the player is detached and handled as the player.
        if out
            .iter()
            .any(|&e| e != player && is_descendant(world, player, e))
        {
            world.detach(player);
            if !out.contains(&player) {
                out.insert(0, player);
            }
        }
        out.sort_by_key(|&e| e != player);
        for e in out {
            if !world.is_alive(e) || self.handled(world, e) {
                continue;
            }
            if e == player {
                world.teleport(e, Transform::from_translation(self.last_safe));
                let s = self.last_safe;
                let w = format!(
                    "the player left the region's bound and returns to ({:.1}, {:.1}, {:.1})",
                    s.x, s.y, s.z
                );
                log::warn!("{w}");
                warnings.push(w);
                continue;
            }
            let persistent = world.get::<Persistent>(e).map(|p| p.0);
            let w = match persistent {
                Some(id) => {
                    streaming.destroy(world, id);
                    format!(
                        "the persistent entity {id:#x} left the region's bound and is destroyed"
                    )
                }
                None => {
                    world.despawn(e);
                    format!("the entity {e:?} left the region's bound and is despawned")
                }
            };
            log::warn!("{w}");
            warnings.push(w);
        }
        warnings
    }
}
