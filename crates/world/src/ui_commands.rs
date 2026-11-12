//! The engine's item UI commands (ENG-ENT, Transfers): each calls the operation the
//! matching effect calls, after the game's transfer or equip check, which can refuse with
//! a reason for the screen. Effects skip both checks.

use mudwright_ecs::World;

use crate::effects::{Effect, EffectCx, apply_ui};
use crate::entity_logic::with_streaming;
use crate::inventory::Dest;
use crate::stream::Streaming;

/// A transfer a player asks for, as the transfer check sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferRequest {
    /// The stack.
    pub stack: u64,
    /// Its carrier, or `None` if it lies in the world.
    pub from: Option<u64>,
    /// Where it goes.
    pub to: Dest,
    /// How many.
    pub count: u32,
}

/// A game's transfer check: `Err` refuses with a reason to show.
type TransferFn = dyn Fn(&World, &TransferRequest) -> Result<(), String>;
/// A game's equip check: the item and the slot; `Err` refuses with a reason to show.
type EquipFn = dyn Fn(&World, u64, &str) -> Result<(), String>;

/// The game's transfer check, as a world resource.
pub struct TransferCheck(pub Box<TransferFn>);

/// The game's equip check, as a world resource.
pub struct EquipCheck(pub Box<EquipFn>);

fn transfer_checked(world: &mut World, stack: u64, to: Dest, count: u32) -> Result<(), String> {
    let from = world
        .try_resource::<Streaming>()
        .ok_or_else(|| "no world is loaded".to_owned())?
        .carrier_of(stack);
    if let Some(check) = world.try_resource::<TransferCheck>() {
        (check.0)(
            world,
            &TransferRequest {
                stack,
                from,
                to,
                count,
            },
        )?;
    }
    with_streaming(world, |world, s| {
        let mut next = s.counter();
        let mut ids = || {
            let id = next;
            next += 1;
            id
        };
        let r = s.transfer(world, &mut ids, stack, to, count);
        s.set_counter(next);
        r.map(|_| ())
    })
    .unwrap_or_else(|| Err("no world is loaded".to_owned()))
}

fn player(world: &World) -> Result<u64, String> {
    world
        .try_resource::<Streaming>()
        .and_then(|s| s.player_id())
        .ok_or_else(|| "there is no player".to_owned())
}

/// `pickup(stack, count)`: up to `count` of a stack lying in the world, to the player.
pub fn pickup(world: &mut World, stack: u64, count: u32) -> Result<(), String> {
    let p = player(world)?;
    transfer_checked(world, stack, Dest::Carrier(p), count)
}

/// `drop(stack, count)`: up to `count` out of the player's inventory into the world.
pub fn drop_stack(world: &mut World, stack: u64, count: u32) -> Result<(), String> {
    transfer_checked(world, stack, Dest::Drop, count)
}

/// `move(stack, to, count)`: up to `count` to another carrier or container item.
pub fn move_stack(world: &mut World, stack: u64, to: u64, count: u32) -> Result<(), String> {
    transfer_checked(world, stack, Dest::Carrier(to), count)
}

/// `equip(stack, slot)`: equips, through the equip check.
pub fn equip_stack(world: &mut World, stack: u64, slot: &str) -> Result<(), String> {
    if let Some(check) = world.try_resource::<EquipCheck>() {
        (check.0)(world, stack, slot)?;
    }
    with_streaming(world, |world, s| s.equip(world, stack, slot))
        .unwrap_or_else(|| Err("no world is loaded".to_owned()))
}

/// `unequip(stack)`: removes the equipped mark.
pub fn unequip_stack(world: &mut World, stack: u64) -> Result<(), String> {
    with_streaming(world, |world, s| s.unequip(world, stack))
        .ok_or_else(|| "no world is loaded".to_owned())
}

/// `use(stack)`: the use operation, with the player as `user`. Its effects are queued for
/// the next tick, and skip both checks.
pub fn use_stack(world: &mut World, stack: u64) -> Result<(), String> {
    let p = player(world)?;
    let effects = crate::item_use::use_item(world, p, stack)?;
    apply_ui(
        world,
        Effect::new("use", "use", move |cx: &mut EffectCx<'_, '_>| {
            for e in effects {
                cx.queue(e);
            }
        }),
    );
    Ok(())
}
