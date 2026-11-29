//! Equipment (ENG-ENT, Equipment): the equipped mark on an item entity, which names its
//! slot, the event each change of a mark sends, and equipping and unequipping.

use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::World;

use crate::define::ITEM_KIND;
use crate::stream::{Resolved, Streaming};

serial_struct! {
    /// The equipped mark: the slot an item is equipped in. It is the only record of
    /// equipping.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Equipped { pub slot: String }
}

/// One change of an equipped mark: equipping, unequipping, a displaced item, a transfer
/// that removes a mark, or an equipped item destroyed. Spawning, unloading, and loading
/// send none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquipChanged {
    /// The item.
    pub item: u64,
    /// Its carrier.
    pub carrier: Option<u64>,
    /// The slot.
    pub slot: String,
    /// Whether the mark was put on, or taken off.
    pub equipped: bool,
}

/// Registers the equipped mark and its event.
pub fn register_equipment(world: &mut World) {
    world.register_serial::<Equipped>("equipped");
    world.register_event::<EquipChanged>("equip_changed");
}

impl Streaming {
    /// The slot an item is equipped in, if any.
    pub fn equipped_slot(&self, world: &World, id: u64) -> Option<String> {
        let v = match self.resolve(id) {
            Resolved::Live(e) => world
                .serialize_entity(e)
                .into_iter()
                .find(|(n, _)| *n == "equipped")
                .map(|(_, v)| v),
            Resolved::NotLoaded => self.stored_component(id, "equipped"),
            _ => None,
        };
        v.and_then(|v| Equipped::from_value(&v)).map(|e| e.slot)
    }

    /// The item a carrier has equipped in a slot, found by scanning its items.
    pub fn in_slot(&self, world: &World, carrier: u64, slot: &str) -> Option<u64> {
        self.carried_items(carrier)
            .into_iter()
            .find(|id| self.equipped_slot(world, *id).as_deref() == Some(slot))
    }

    fn set_mark(&mut self, world: &mut World, id: u64, slot: Option<&str>) {
        match (self.resolve(id), slot) {
            (Resolved::Live(e), Some(slot)) => {
                if let Err(err) = world.deserialize_component(
                    e,
                    "equipped",
                    &Equipped {
                        slot: slot.to_owned(),
                    }
                    .to_value(),
                ) {
                    log::warn!("{id:#x}: {err}");
                }
            }
            (Resolved::Live(e), None) => world.remove_component_named(e, "equipped"),
            (_, Some(slot)) => {
                let value = Equipped {
                    slot: slot.to_owned(),
                }
                .to_value();
                if let Err(err) = self.set_stored_component(id, "equipped", value) {
                    log::warn!("{err}");
                }
            }
            (_, None) => self.clear_stored_mark(id),
        }
    }

    fn clear_stored_mark(&mut self, id: u64) {
        // A starting item equipped by content loses a mark content gave it.
        let content_marked = self.content_values(id).iter().any(|(n, _)| n == "equipped");
        if content_marked && !self.extras.contains_key(&id) {
            self.extras.insert(
                id,
                crate::stream::StoredExtra {
                    parent: self.content_parent(id),
                    carrier: self.content_carrier(id),
                    ..Default::default()
                },
            );
        }
        if let Some(x) = self.extras.get_mut(&id) {
            x.components.retain(|(n, _)| n != "equipped");
            if content_marked && !x.lost.iter().any(|n| n == "equipped") {
                x.lost.push("equipped".to_owned());
            }
        }
    }

    /// Takes an item's equipped mark off, and its wield mark with it, sending one event;
    /// nothing if it has none.
    pub(crate) fn clear_mark(&mut self, world: &mut World, id: u64) {
        if let Some(slot) = self.equipped_slot(world, id) {
            let carrier = self.carrier_of(id);
            self.set_mark(world, id, None);
            self.set_wield_mark(world, id, false);
            world.send_event(EquipChanged {
                item: id,
                carrier,
                slot,
                equipped: false,
            });
        }
    }

    /// Equips a carried item in a slot it lists, if its carrier holds it directly; an item
    /// already in that slot of the carrier is unequipped (ENG-ENT, Equipment). Each change
    /// of a mark sends one event. An error, changing nothing, if the item can't go there.
    pub fn equip(&mut self, world: &mut World, item: u64, slot: &str) -> Result<(), String> {
        let entry = self
            .entry_of(item)
            .filter(|e| e.kind == ITEM_KIND)
            .ok_or_else(|| format!("{item:#x} isn't an item"))?;
        let info = self
            .definitions()
            .items()
            .item(&entry.id)
            .cloned()
            .unwrap_or_default();
        if !info.slots.iter().any(|s| s == slot) {
            return Err(format!("`{}` doesn't fit the slot `{slot}`", entry.id));
        }
        let carrier = self
            .carrier_of(item)
            .ok_or_else(|| format!("`{}` isn't carried", entry.id))?;
        if self.item_entry(carrier).is_some() {
            return Err(format!(
                "`{}` sits in a container item; its carrier must hold it directly",
                entry.id
            ));
        }
        if self.equipped_slot(world, item).as_deref() == Some(slot) {
            return Ok(());
        }
        if let Some(other) = self.in_slot(world, carrier, slot) {
            self.clear_mark(world, other);
        }
        self.clear_mark(world, item);
        self.set_mark(world, item, Some(slot));
        world.send_event(EquipChanged {
            item,
            carrier: Some(carrier),
            slot: slot.to_owned(),
            equipped: true,
        });
        Ok(())
    }

    /// Takes an item's equipped mark off.
    pub fn unequip(&mut self, world: &mut World, item: u64) {
        self.clear_mark(world, item);
    }
}

#[cfg(test)]
mod tests;
