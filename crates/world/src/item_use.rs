//! Item use (ENG-ENT, Item use): the use operation runs an item's use block with `user`
//! and `item` bound, then removes the consumed count, and sends one event.

use mudwright_content::{RunValue, eval};
use mudwright_ecs::World;

use std::rc::Rc;
use std::sync::Arc;

use crate::define::ItemUse;
use crate::effects::{Effect, EffectCx, LogicFns, SharedLogic, WorldEnv, content_effects_bound};
use crate::stream::{Resolved, Streaming};

/// One successful use, naming the user and the item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemUsed {
    /// Who used it.
    pub user: u64,
    /// The stack used.
    pub item: u64,
}

/// Whether a use is available, changing nothing: `Err` gives why not, so a screen can show
/// an unavailable use (ENG-ENT, Item use).
pub fn use_available(world: &World, user: u64, stack: u64) -> Result<(), String> {
    checked(world, user, stack).map(|_| ())
}

/// What an available use runs with.
struct Checked {
    fns: Rc<LogicFns>,
    item: String,
    block: Arc<ItemUse>,
    bound: Vec<(String, RunValue)>,
}

/// The checks of a use, which change nothing.
fn checked(world: &World, user: u64, stack: u64) -> Result<Checked, String> {
    let fns = world
        .try_resource::<SharedLogic>()
        .map(|l| l.0.clone())
        .ok_or_else(|| "no logic is registered".to_owned())?;
    let (item, block) = {
        let s = world
            .try_resource::<Streaming>()
            .ok_or_else(|| "no world is loaded".to_owned())?;
        let item = s
            .item_entry(stack)
            .ok_or_else(|| format!("{stack:#x} isn't an item"))?;
        let block = s
            .definitions()
            .use_of(&item)
            .cloned()
            .ok_or_else(|| format!("`{item}` has no use block"))?;
        if !matches!(s.resolve(user), Resolved::Live(_) | Resolved::NotLoaded)
            || !s.carried_deep(user).contains(&stack)
        {
            return Err(format!("{user:#x} doesn't carry `{item}`"));
        }
        let pending = s.pending_use.get(&stack).copied().unwrap_or(0);
        if block.consume + pending > s.count_of(world, stack) {
            return Err(format!("`{item}` has too few left to use"));
        }
        (item, block)
    };
    let bound = vec![
        ("user".to_owned(), RunValue::Entity(user)),
        ("item".to_owned(), RunValue::Entity(stack)),
    ];
    if let Some(when) = &block.when
        && eval(when, &WorldEnv::bound(world, &fns, &bound)) != RunValue::Bool(true)
    {
        return Err(format!("`{item}` can't be used now"));
    }
    Ok(Checked {
        fns,
        item,
        block,
        bound,
    })
}

/// The use operation: if the use is available ([`use_available`]), it sends one event and
/// returns the use block's effects in order, followed by the removal of `consume`, for the
/// caller to queue. A use is unavailable, changing nothing, if the item has no use block,
/// `user` doesn't carry it at any level, `consume` exceeds the stack's count less what
/// queued uses will remove, or `when` is false.
pub fn use_item(world: &World, user: u64, stack: u64) -> Result<Vec<Effect>, String> {
    let Checked {
        fns,
        item,
        block,
        bound,
    } = checked(world, user, stack)?;
    if let Some(mut s) = world.try_resource_mut::<Streaming>() {
        *s.pending_use.entry(stack).or_default() += block.consume;
    }
    world.send_event(ItemUsed { user, item: stack });
    let mut effects = content_effects_bound(&item, &block.effects, &fns, &bound);
    let consume = block.consume;
    effects.push(Effect::new(
        item.as_str(),
        "consume",
        move |cx: &mut EffectCx<'_, '_>| {
            cx.commands.run(move |world| {
                crate::entity_logic::with_streaming(world, |world, s| {
                    if let Some(p) = s.pending_use.get_mut(&stack) {
                        *p = p.saturating_sub(consume);
                    }
                    // What is left, if the stack has shrunk.
                    if consume > 0
                        && matches!(s.resolve(stack), Resolved::Live(_) | Resolved::NotLoaded)
                    {
                        let have = s.count_of(world, stack);
                        if consume >= have {
                            s.destroy(world, stack);
                        } else {
                            s.set_count(world, stack, have - consume);
                        }
                    }
                });
            });
        },
    ));
    Ok(effects)
}

#[cfg(test)]
mod tests;
