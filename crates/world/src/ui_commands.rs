//! UI commands: the player actions screens issue, queued for the next tick's pre-tick phase
//! in states that run ticks and applied at the end of the UI update in states that don't
//! (ENG-LOOP, Pre-tick queue), with a refusal's reason kept for the screen that issued it.
//! And the engine's item UI commands (ENG-ENT, Transfers): each calls the operation the
//! matching effect calls, after the game's transfer or equip check, which can refuse with
//! a reason for the screen. Effects skip both checks.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use mudwright_ecs::{Phase, ScheduleBuilder, World};

use crate::effects::{Effect, EffectCx, EffectQueue, apply_ui};
use crate::entity_logic::with_streaming;
use crate::inventory::Dest;
use crate::stream::Streaming;

type Run = Box<dyn FnOnce(&mut World) -> Result<(), String>>;

/// A player action from a screen, queued for the simulation instead of changing the world
/// directly (ENG-ARCH, Logic in content). `Err` refuses with a reason for the screen.
pub struct UiCommand {
    name: String,
    screen: String,
    run: Run,
}

impl UiCommand {
    /// A command named for the log, which runs `run` when applied.
    pub fn new(name: &str, run: impl FnOnce(&mut World) -> Result<(), String> + 'static) -> Self {
        Self {
            name: name.to_owned(),
            screen: String::new(),
            run: Box::new(run),
        }
    }

    /// An effect chosen in the UI, such as a dialogue choice's: applied at once when the
    /// command is, and what it queues waits for the next tick (ENG-ARCH, Logic in content).
    pub fn effect(effect: Effect) -> Self {
        let name = format!("effect of `{}`", effect.entry());
        Self::new(&name, move |world| {
            apply_ui(world, effect);
            Ok(())
        })
    }

    /// The same command, issued by the named screen, which receives its refusal.
    pub fn from_screen(mut self, screen: &str) -> Self {
        self.screen = screen.to_owned();
        self
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The screen that issued it; empty if none did.
    pub fn screen(&self) -> &str {
        &self.screen
    }
}

impl fmt::Debug for UiCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UiCommand")
            .field("name", &self.name)
            .field("screen", &self.screen)
            .finish_non_exhaustive()
    }
}

/// The world resource holding the queued UI commands, and the latest refusal's reason for
/// each screen until it takes it. Both are transient: saves hold neither.
#[derive(Default)]
pub struct UiCommands {
    queued: VecDeque<UiCommand>,
    refused: BTreeMap<String, String>,
}

/// Installs the UI command queue and the hook that applies it at the start of pre-tick, after
/// the deferred effects; [`crate::install_effects`] calls it, so the two keep their order.
pub fn install_ui_commands(world: &mut World, schedule: &mut ScheduleBuilder) {
    world.insert_resource(UiCommands::default());
    schedule.add_start_hook(Box::new(|world, phase| {
        if phase == Phase::PreTick {
            apply_ui_commands(world);
        }
    }));
}

/// Queues UI commands behind those already queued.
pub fn queue_ui_commands(world: &mut World, commands: impl IntoIterator<Item = UiCommand>) {
    if !world.contains_resource::<UiCommands>() {
        world.insert_resource(UiCommands::default());
    }
    world.resource_mut::<UiCommands>().queued.extend(commands);
}

/// How many UI commands are queued: a pending save waits until none is (ENG-LOOP-045).
pub fn ui_commands_queued(world: &World) -> usize {
    world
        .try_resource::<UiCommands>()
        .map_or(0, |c| c.queued.len())
}

/// Applies the queued UI commands, first in, first out; a refusal's reason is kept for the
/// screen that issued the command. Commands queued meanwhile wait for the next application.
pub fn apply_ui_commands(world: &mut World) {
    let batch: Vec<UiCommand> = match world.try_resource_mut::<UiCommands>() {
        Some(mut c) => c.queued.drain(..).collect(),
        None => return,
    };
    for command in batch {
        if let Err(reason) = (command.run)(world) {
            log::debug!(
                "the UI command {} from `{}` was refused: {reason}",
                command.name,
                command.screen
            );
            if let Some(mut c) = world.try_resource_mut::<UiCommands>() {
                c.refused.insert(command.screen, reason);
            }
        }
    }
}

/// The reason of the latest refused command the screen issued since it last took one.
pub fn take_refusal(world: &World, screen: &str) -> Option<String> {
    world
        .try_resource_mut::<UiCommands>()
        .and_then(|mut c| c.refused.remove(screen))
}

/// Clears the deferred-effect queue, the queued UI commands, and the refusals, as unloading
/// the world does (ENG-LOOP-036).
pub fn clear_queues(world: &World) {
    if let Some(mut q) = world.try_resource_mut::<EffectQueue>() {
        q.clear();
    }
    if let Some(mut c) = world.try_resource_mut::<UiCommands>() {
        c.queued.clear();
        c.refused.clear();
    }
}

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

#[cfg(test)]
mod tests;
