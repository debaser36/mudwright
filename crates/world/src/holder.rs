//! Holder areas: which area holds each live persistent entity (ENG-WORLD, Area record).

use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};

use crate::place::DEFAULT_LOAD_DISTANCE;
use crate::stream::{Area, AreaStage, EntityState, Persistent, Streaming};

/// What holds a live persistent entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    /// A loaded area.
    Area(String),
    /// The region, while no loaded area is near.
    Region,
    /// Another entity carries it, by persistent ID.
    Carried(u64),
    /// It is the player, whom nothing holds.
    Player,
}

fn position(world: &World, e: Entity) -> Option<Vec3> {
    world.get::<Transform>(e).map(|t| t.translation)
}

impl Streaming {
    /// A live entity's holder; `None` if it isn't live.
    pub fn holder(&self, id: u64) -> Option<Holder> {
        if self.player == Some(id) {
            return Some(Holder::Player);
        }
        if let Some(c) = self.carried.get(&id) {
            return Some(Holder::Carried(*c));
        }
        if self.region_live.contains(&id) {
            return Some(Holder::Region);
        }
        self.areas
            .iter()
            .find(|(_, a)| a.live.contains(&id))
            .map(|(name, _)| Holder::Area(name.clone()))
    }

    /// The nearest loaded area that isn't always-loaded. Standing inside several is a tie at
    /// 0: the current holder stays if it is one of them, and otherwise the entry ID that
    /// sorts first wins.
    fn nearest_loaded(&self, p: Vec3, current: Option<&str>) -> Option<String> {
        let mut best: Option<(f32, &str)> = None;
        for (id, info) in &self.table.areas {
            let loaded = self
                .areas
                .get(id)
                .is_some_and(|a| a.stage == AreaStage::Loaded);
            if !loaded || info.load_distance.is_none() {
                continue;
            }
            let d = info.distance(p);
            match best {
                Some((bd, _)) if d > bd => {}
                Some((bd, bid)) if d == bd => {
                    if Some(id.as_str()) == current && Some(bid) != current {
                        best = Some((d, id));
                    }
                }
                _ => best = Some((d, id)),
            }
        }
        best.map(|(_, id)| id.to_owned())
    }

    /// Despawns a live entity into the stored state, held by `holder`.
    fn despawn_stored(
        &mut self,
        world: &mut World,
        e: Entity,
        id: u64,
        holder: &str,
        transform: Transform,
    ) {
        world.despawn(e);
        self.entities.remove(&id);
        self.last_pos.remove(&id);
        self.states.insert(
            id,
            EntityState::Stored {
                transform,
                holder: holder.to_owned(),
            },
        );
    }

    /// The nearest area of the area table that isn't always-loaded, loaded or not.
    pub(crate) fn nearest_area(&self, p: Vec3) -> Option<String> {
        self.nearest_in_table(p)
    }

    fn nearest_in_table(&self, p: Vec3) -> Option<String> {
        self.table
            .areas
            .values()
            .filter(|a| a.bounds.is_some() && a.load_distance.is_some())
            .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
            .map(|a| a.id.clone())
    }

    /// Whether the entity follows another: carried, or the child of a persistent entity.
    fn follows(&self, world: &World, id: u64, e: Entity) -> bool {
        self.carried.contains_key(&id)
            || self.player == Some(id)
            || world
                .parent(e)
                .is_some_and(|p| world.get::<Persistent>(p).is_some())
    }

    /// Re-checks one live entity's holder. `current` is the area being processed, out of
    /// the map, if the entity is its own.
    pub(crate) fn recheck(
        &mut self,
        world: &mut World,
        id: u64,
        current: Option<(&str, &mut Area)>,
    ) {
        let Some(&e) = self.entities.get(&id) else {
            return;
        };
        if self.follows(world, id, e) {
            return;
        }
        let Some(p) = position(world, e) else {
            return;
        };
        self.last_pos.insert(id, p);
        let (current_name, current_area) = match current {
            Some((name, area)) => (Some(name.to_owned()), Some(area)),
            None => (None, None),
        };
        let old = match &current_name {
            Some(n) => Holder::Area(n.clone()),
            None => match self.holder(id) {
                Some(h) => h,
                None => return,
            },
        };
        let old_area = match &old {
            Holder::Area(a) => Some(a.as_str()),
            _ => None,
        };
        let new = match self.nearest_loaded(p, old_area) {
            Some(a) => Holder::Area(a),
            // Beyond the region's reach, the nearest area in the table holds it, stored.
            None if p.distance(self.focus) > DEFAULT_LOAD_DISTANCE => {
                match self.nearest_in_table(p) {
                    Some(a) if Some(a.as_str()) == old_area => return,
                    Some(a) => Holder::Area(a),
                    None => Holder::Region,
                }
            }
            None => Holder::Region,
        };
        if new == old {
            return;
        }
        match &old {
            Holder::Area(name) => {
                if let Some(a) = current_area {
                    a.live.retain(|l| *l != id);
                } else if let Some(a) = self.areas.get_mut(name) {
                    a.live.retain(|l| *l != id);
                }
            }
            Holder::Region => self.region_live.retain(|l| *l != id),
            Holder::Carried(_) | Holder::Player => return,
        }
        match &new {
            Holder::Area(name) => match self.areas.get_mut(name) {
                Some(a) if a.stage == AreaStage::Loaded => a.live.push(id),
                _ => {
                    let transform = world.get::<Transform>(e).map(|t| *t).unwrap_or_default();
                    let name = name.clone();
                    self.despawn_stored(world, e, id, &name, transform);
                    return;
                }
            },
            Holder::Region => self.region_live.push(id),
            Holder::Carried(_) | Holder::Player => {}
        }
        log::trace!("{id:#x} is now held by {new:?}");
    }

    /// The periodic check, about once per second: every moving entity, one whose position
    /// changed since its last check, passes to the nearest loaded area, or to the region.
    pub fn check_holders(&mut self, world: &mut World) {
        let mut ids: Vec<u64> = self.entities.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(&e) = self.entities.get(&id) else {
                continue;
            };
            let moved = position(world, e) != self.last_pos.get(&id).copied();
            if moved || self.region_live.contains(&id) {
                self.recheck(world, id, None);
            }
        }
    }

    /// Stores region-held entities beyond the default load distance of the focus, with the
    /// nearest area in the area table as their holder.
    pub(crate) fn store_far_region_entities(&mut self, world: &mut World) {
        let focus = self.focus;
        for id in std::mem::take(&mut self.region_live) {
            let Some(&e) = self.entities.get(&id) else {
                continue;
            };
            let Some(p) = position(world, e) else {
                continue;
            };
            if p.distance(focus) <= DEFAULT_LOAD_DISTANCE {
                self.region_live.push(id);
                continue;
            }
            let holder = self.nearest_in_table(p).unwrap_or_default();
            let transform = world.get::<Transform>(e).map(|t| *t).unwrap_or_default();
            world.despawn(e);
            self.entities.remove(&id);
            self.last_pos.remove(&id);
            self.states
                .insert(id, EntityState::Stored { transform, holder });
        }
    }

    /// Moves a stored entity, as plausible simulation does: it is stored at the new position,
    /// held by `area`, and spawns there in the next step if that area is loaded.
    pub fn move_stored(&mut self, id: u64, area: &str, transform: Transform) {
        if !matches!(self.states.get(&id), Some(EntityState::Stored { .. })) {
            return;
        }
        self.states.insert(
            id,
            EntityState::Stored {
                transform,
                holder: area.to_owned(),
            },
        );
        if let Some(a) = self.areas.get_mut(area)
            && a.stage == AreaStage::Loaded
        {
            a.arrivals.push(id);
        }
    }

    /// Spawns the player, a persistent entity that no area holds and that never unloads
    /// while a world is present.
    pub fn spawn_player(&mut self, world: &mut World, id: u64, transform: Transform) -> Entity {
        let e = world.spawn();
        world.insert(e, Persistent(id));
        world.insert(e, crate::physics::Player);
        world.insert(e, crate::trigger::QuietArrival);
        world.insert(e, transform);
        world.teleport(e, transform);
        self.states.insert(id, EntityState::Live(e));
        self.entities.insert(id, e);
        self.player = Some(id);
        e
    }

    /// The player's persistent ID, once spawned.
    pub fn player_id(&self) -> Option<u64> {
        self.player
    }

    /// The player's entity, if spawned.
    pub fn player_entity(&self) -> Option<Entity> {
        self.player.and_then(|id| self.entities.get(&id).copied())
    }

    /// Makes one live entity carried by another: it follows its carrier and no area holds it.
    pub fn carry(&mut self, world: &mut World, id: u64, carrier: u64) {
        let (Some(&e), Some(&c)) = (self.entities.get(&id), self.entities.get(&carrier)) else {
            return;
        };
        for a in self.areas.values_mut() {
            a.live.retain(|l| *l != id);
            a.queue.retain(|l| *l != id);
        }
        self.region_live.retain(|l| *l != id);
        self.carried.insert(id, carrier);
        self.index_carrier(id, Some(carrier));
        world.attach(e, c);
    }
}
