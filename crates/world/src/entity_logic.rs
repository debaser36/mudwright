//! The query functions and effect types of ENG-ENT's content interface, registered with
//! their implementations. They reach entities through the streaming state the world layer
//! lends while logic runs ([`crate::access::lend`]), so they work on loaded and not-loaded
//! entities alike.

use std::rc::Rc;

use mudwright_content::{LogicRegistry, RunValue, Type};
use mudwright_core::serial::{EntryRef, Serial};
use mudwright_ecs::{Transform, World};

use crate::access::id_of;
use crate::define::{ITEM_KIND, SLOT_KIND};
use crate::effects::{EffectCx, LogicFns};
use crate::inventory::Dest;
use crate::stream::{Resolved, Streaming};

/// Runs `f` with the streaming state taken out of the world, then puts it back; `None` if
/// no streaming state is lent.
pub fn with_streaming<R>(
    world: &mut World,
    f: impl FnOnce(&mut World, &mut Streaming) -> R,
) -> Option<R> {
    let mut s = world.remove_resource::<Streaming>()?;
    let r = f(world, &mut s);
    world.insert_resource(s);
    Some(r)
}

/// Runs `f` with fresh spawned IDs from the streaming state's counter.
fn with_ids<R>(
    world: &mut World,
    s: &mut Streaming,
    f: impl FnOnce(&mut World, &mut Streaming, &mut dyn FnMut() -> u64) -> R,
) -> R {
    let mut next = s.counter();
    let mut ids = || {
        let id = next;
        next += 1;
        id
    };
    let r = f(world, s, &mut ids);
    s.set_counter(next);
    r
}

fn entry_id(v: Option<&RunValue>) -> Option<String> {
    match v {
        Some(RunValue::Entry(_, id)) => Some(id.clone()),
        _ => None,
    }
}

fn int(v: Option<&RunValue>) -> i64 {
    match v {
        Some(RunValue::Int(n)) => *n,
        _ => 0,
    }
}

/// How many of an item entry a carrier holds, at any level.
fn count_held(world: &World, s: &Streaming, carrier: u64, item: &str) -> i64 {
    s.carried_deep(carrier)
        .into_iter()
        .filter(|id| s.item_entry(*id).as_deref() == Some(item))
        .map(|id| i64::from(s.count_of(world, id)))
        .sum()
}

/// Reads through the lent streaming state; `absent` if none is lent.
fn reading<R>(world: &World, absent: R, f: impl FnOnce(&Streaming) -> R) -> R {
    match world.try_resource::<Streaming>() {
        Some(s) => f(&s),
        None => absent,
    }
}

/// Whether an entity is absent: destroyed, gone, or unknown.
fn absent(s: &Streaming, id: u64) -> bool {
    !matches!(s.resolve(id), Resolved::Live(_) | Resolved::NotLoaded)
}

/// Queues a world-layer operation from an effect, applied at the phase's flush with the
/// streaming state; its error is logged as a warning, naming the effect.
fn deferred(
    cx: &mut EffectCx<'_, '_>,
    name: &'static str,
    f: impl FnOnce(&mut World, &mut Streaming, &mut dyn FnMut() -> u64) -> Result<(), String> + 'static,
) {
    cx.commands.run(move |world| {
        let done = with_streaming(world, |world, s| {
            with_ids(world, s, |world, s, ids| f(world, s, ids))
        });
        match done {
            Some(Ok(())) => {}
            Some(Err(e)) => log::warn!("`{name}` did nothing: {e}"),
            None => log::warn!("`{name}` did nothing: no world is loaded"),
        }
    });
}

/// Registers the query functions and effect types of ENG-ENT's content interface. An
/// `entry` parameter takes a defining entry of `defining` that isn't unique.
pub fn register_entity_logic(logic: &mut LogicRegistry, fns: &mut LogicFns, defining: &[String]) {
    let item = || Type::Entry(ITEM_KIND.to_owned());
    let slot = || Type::Entry(SLOT_KIND.to_owned());
    let mut query = |name: &str, params: Vec<Type>, returns: Type, f: crate::effects::QueryFn| {
        logic.query(name, params, returns);
        fns.queries.push(f);
    };
    query(
        "has_item",
        vec![item()],
        Type::Bool,
        Rc::new(|world, args| {
            let Some(item) = entry_id(args.first()) else {
                return RunValue::Bool(false);
            };
            RunValue::Bool(reading(world, false, |s| {
                s.player_id()
                    .is_some_and(|p| count_held(world, s, p, &item) > 0)
            }))
        }),
    );
    query(
        "item_count",
        vec![item()],
        Type::Int,
        Rc::new(|world, args| {
            let Some(item) = entry_id(args.first()) else {
                return RunValue::Int(0);
            };
            RunValue::Int(reading(world, 0, |s| {
                s.player_id().map_or(0, |p| count_held(world, s, p, &item))
            }))
        }),
    );
    query(
        "carries",
        vec![Type::Entity, item()],
        Type::Bool,
        Rc::new(|world, args| {
            let (Some(c), Some(item)) = (args.first().and_then(id_of), entry_id(args.get(1)))
            else {
                return RunValue::Bool(false);
            };
            RunValue::Bool(reading(world, false, |s| {
                !absent(s, c) && count_held(world, s, c, &item) > 0
            }))
        }),
    );
    query(
        "carried_count",
        vec![Type::Entity, item()],
        Type::Int,
        Rc::new(|world, args| {
            let (Some(c), Some(item)) = (args.first().and_then(id_of), entry_id(args.get(1)))
            else {
                return RunValue::Int(0);
            };
            RunValue::Int(reading(world, 0, |s| {
                if absent(s, c) {
                    0
                } else {
                    count_held(world, s, c, &item)
                }
            }))
        }),
    );
    query(
        "carried_items",
        vec![Type::Entity],
        Type::Collection(Box::new(Type::Entity)),
        Rc::new(|world, args| {
            let Some(c) = args.first().and_then(id_of) else {
                return RunValue::Collection(Vec::new());
            };
            RunValue::Collection(reading(world, Vec::new(), |s| {
                if absent(s, c) {
                    return Vec::new();
                }
                s.carried_items(c)
                    .into_iter()
                    .map(RunValue::Entity)
                    .collect()
            }))
        }),
    );
    query(
        "slot_filled",
        vec![Type::Entity, slot()],
        Type::Bool,
        Rc::new(|world, args| {
            let (Some(c), Some(slot)) = (args.first().and_then(id_of), entry_id(args.get(1)))
            else {
                return RunValue::Bool(false);
            };
            RunValue::Bool(reading(world, false, |s| {
                !absent(s, c) && s.in_slot(world, c, &slot).is_some()
            }))
        }),
    );
    crate::access::register_access_logic(logic, fns);

    let mut effect = |name: &str, params: Vec<Type>, f: crate::effects::EffectFn| {
        logic.effect(name, params);
        fns.effects.push(f);
    };
    effect(
        "spawn_at",
        vec![Type::Template(defining.to_vec()), Type::Entity],
        Rc::new(|args, cx| {
            let entry = match args.first() {
                Some(RunValue::Entry(kind, id)) => EntryRef {
                    kind: kind.clone(),
                    id: id.clone(),
                },
                _ => return,
            };
            let Some(at) = args.get(1).and_then(id_of) else {
                return;
            };
            deferred(cx, "spawn_at", move |world, s, ids| {
                let t = match s.resolve(at) {
                    Resolved::Live(e) => world.get::<Transform>(e).map(|t| *t),
                    Resolved::NotLoaded => s
                        .stored_component(at, "transform")
                        .and_then(|v| Transform::from_value(&v)),
                    _ => None,
                }
                .ok_or_else(|| format!("the entity {at:#x} is absent"))?;
                let t = Transform { scale: 1.0, ..t };
                s.spawn_defined(world, ids, &entry, t)
                    .map(|_| ())
                    .ok_or_else(|| format!("`{}` isn't a defining entry", entry.id))
            });
        }),
    );
    let give = |carrier: Option<u64>, item: Option<String>, count: i64| {
        move |world: &mut World, s: &mut Streaming, ids: &mut dyn FnMut() -> u64| {
            let carrier = carrier
                .or_else(|| s.player_id())
                .ok_or_else(|| "there is no carrier".to_owned())?;
            let item = item.ok_or_else(|| "no item entry".to_owned())?;
            s.give(world, ids, carrier, &item, count).map(|_| ())
        }
    };
    effect(
        "give_item",
        vec![item()],
        Rc::new(move |args, cx| {
            deferred(cx, "give_item", give(None, entry_id(args.first()), 1));
        }),
    );
    effect(
        "give_items",
        vec![Type::Entity, item(), Type::Int],
        Rc::new(move |args, cx| {
            let carrier = args.first().and_then(id_of);
            if carrier.is_none() {
                log::warn!("`give_items` did nothing: no carrier");
                return;
            }
            deferred(
                cx,
                "give_items",
                give(carrier, entry_id(args.get(1)), int(args.get(2))),
            );
        }),
    );
    let take = |carrier: Option<u64>, item: Option<String>, count: i64| {
        move |world: &mut World, s: &mut Streaming, _: &mut dyn FnMut() -> u64| {
            let carrier = carrier
                .or_else(|| s.player_id())
                .ok_or_else(|| "there is no carrier".to_owned())?;
            if absent(s, carrier) {
                return Err(format!("the carrier {carrier:#x} is absent"));
            }
            let item = item.ok_or_else(|| "no item entry".to_owned())?;
            s.take(world, carrier, &item, count).map(|_| ())
        }
    };
    effect(
        "take_item",
        vec![item()],
        Rc::new(move |args, cx| {
            deferred(cx, "take_item", take(None, entry_id(args.first()), 1));
        }),
    );
    effect(
        "take_items",
        vec![Type::Entity, item(), Type::Int],
        Rc::new(move |args, cx| {
            let carrier = args.first().and_then(id_of);
            if carrier.is_none() {
                log::warn!("`take_items` did nothing: no carrier");
                return;
            }
            deferred(
                cx,
                "take_items",
                take(carrier, entry_id(args.get(1)), int(args.get(2))),
            );
        }),
    );
    effect(
        "move_items",
        vec![Type::Entity, Type::Entity, item(), Type::Int],
        Rc::new(|args, cx| {
            let (from, to) = (args.first().and_then(id_of), args.get(1).and_then(id_of));
            let item = entry_id(args.get(2));
            let count = int(args.get(3));
            deferred(cx, "move_items", move |world, s, ids| {
                let (Some(from), Some(to), Some(item)) = (from, to, item) else {
                    return Err("an argument is absent".to_owned());
                };
                if absent(s, from) {
                    return Err(format!("the carrier {from:#x} is absent"));
                }
                s.move_items(world, ids, from, to, &item, count).map(|_| ())
            });
        }),
    );
    effect(
        "drop_item",
        vec![Type::Entity],
        Rc::new(|args, cx| {
            let stack = args.first().and_then(id_of);
            deferred(cx, "drop_item", move |world, s, ids| {
                let stack = stack.ok_or_else(|| "no stack".to_owned())?;
                let n = s.count_of(world, stack);
                s.transfer(world, ids, stack, Dest::Drop, n).map(|_| ())
            });
        }),
    );
    effect(
        "equip",
        vec![Type::Entity, slot()],
        Rc::new(|args, cx| {
            let stack = args.first().and_then(id_of);
            let slot = entry_id(args.get(1));
            deferred(cx, "equip", move |world, s, _| {
                let (Some(stack), Some(slot)) = (stack, slot) else {
                    return Err("an argument is absent".to_owned());
                };
                s.equip(world, stack, &slot)
            });
        }),
    );
    effect(
        "use_item",
        vec![Type::Entity, Type::Entity],
        Rc::new(|args, cx| {
            let (Some(user), Some(stack)) =
                (args.first().and_then(id_of), args.get(1).and_then(id_of))
            else {
                log::warn!("`use_item` did nothing: an argument is absent");
                return;
            };
            match crate::item_use::use_item(cx.world, user, stack) {
                Ok(effects) => {
                    for e in effects {
                        cx.queue(e);
                    }
                }
                Err(e) => log::warn!("`use_item` did nothing: {e}"),
            }
        }),
    );
    effect(
        "unequip",
        vec![Type::Entity],
        Rc::new(|args, cx| {
            let stack = args.first().and_then(id_of);
            deferred(cx, "unequip", move |world, s, _| {
                let stack = stack.ok_or_else(|| "no stack".to_owned())?;
                if absent(s, stack) {
                    return Err(format!("the stack {stack:#x} is absent"));
                }
                s.unequip(world, stack);
                Ok(())
            });
        }),
    );
    register_wield_logic(logic, fns);
    register_visual_effect_logic(logic, fns);
    register_sound_logic(logic, fns);
    crate::notification::register_notification_logic(logic, fns);
}

/// Registers ENG-ANIM's `play_visual_effect(visual_effect, entity)` and
/// `stop_visual_effect(visual_effect, entity)` (ENG-ANIM, Visual effects), which request the
/// start or stop for the next render-extract.
fn register_visual_effect_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    use crate::animation::{EffectPlace, VISUAL_EFFECT_KIND, VisualEffects};
    for (name, play) in [("play_visual_effect", true), ("stop_visual_effect", false)] {
        logic.effect(
            name,
            vec![Type::Entry(VISUAL_EFFECT_KIND.to_owned()), Type::Entity],
        );
        fns.effects.push(Rc::new(move |args, cx| {
            let effect = entry_id(args.first());
            let target = args.get(1).and_then(id_of);
            let entry = cx.entry().to_owned();
            cx.commands.run(move |world| {
                let found = reading(world, Err("no world is loaded".to_owned()), |s| {
                    let (Some(effect), Some(target)) = (effect, target) else {
                        return Err("no effect or entity".to_owned());
                    };
                    let Resolved::Live(entity) = s.resolve(target) else {
                        return Err(format!("the entity {target:#x} isn't spawned"));
                    };
                    let def = s.definitions().visual_effect(&effect).cloned();
                    Ok((effect, entity, def))
                });
                let Some(mut fx) = world.try_resource_mut::<VisualEffects>() else {
                    return;
                };
                match found {
                    Ok((effect, entity, Some(def))) if play => {
                        let place = EffectPlace::Entity {
                            entity,
                            socket: None,
                        };
                        fx.play(&effect, def, place);
                    }
                    Ok((effect, entity, _)) if !play => fx.stop(&effect, entity),
                    Ok((effect, ..)) => {
                        log::warn!("`{name}` in `{entry}` did nothing: no effect `{effect}`");
                    }
                    Err(e) => log::warn!("`{name}` in `{entry}` did nothing: {e}"),
                }
            });
        }));
    }
}

/// Registers ENG-AUD's `play_sound(sound_event)` and `play_sound_at(sound_event, entity)`
/// (ENG-AUD, Sounds from animation, surfaces, and effects), which queue the play for step 6.
/// `play_sound_at` on an entity that isn't spawned plays nothing and warns.
fn register_sound_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    use crate::sound_event::SOUND_EVENT_KIND;
    use crate::sounds::{SoundPlace, queue_sound};
    logic.effect("play_sound", vec![Type::Entry(SOUND_EVENT_KIND.to_owned())]);
    fns.effects.push(Rc::new(|args, cx| {
        let Some(event) = entry_id(args.first()) else {
            return;
        };
        cx.commands
            .run(move |world| queue_sound(world, event.into(), SoundPlace::Flat));
    }));
    logic.effect(
        "play_sound_at",
        vec![Type::Entry(SOUND_EVENT_KIND.to_owned()), Type::Entity],
    );
    fns.effects.push(Rc::new(|args, cx| {
        let event = entry_id(args.first());
        let target = args.get(1).and_then(id_of);
        let entry = cx.entry().to_owned();
        cx.commands.run(move |world| {
            let found = reading(world, Err("no world is loaded".to_owned()), |s| {
                let (Some(event), Some(target)) = (event, target) else {
                    return Err("no sound event or entity".to_owned());
                };
                match s.resolve(target) {
                    Resolved::Live(entity) => Ok((event, entity)),
                    _ => Err(format!("the entity {target:#x} isn't spawned")),
                }
            });
            match found {
                Ok((event, entity)) => {
                    let place = SoundPlace::Entity {
                        entity,
                        socket: None,
                    };
                    queue_sound(world, event.into(), place);
                }
                Err(e) => log::warn!("`play_sound_at` in `{entry}` did nothing: {e}"),
            }
        });
    }));
}

/// Registers ENG-ANIM's `is_wielded(stack)`, `wield(stack)`, and `stow(stack)` (ENG-ANIM,
/// Worn items). A `wield` that can't happen warns with the stack and the effect's entry.
fn register_wield_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    logic.query("is_wielded", vec![Type::Entity], Type::Bool);
    fns.queries.push(Rc::new(|world, args| {
        let Some(stack) = args.first().and_then(id_of) else {
            return RunValue::Bool(false);
        };
        RunValue::Bool(reading(world, false, |s| s.is_wielded(world, stack)))
    }));
    logic.effect("wield", vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx| {
        let stack = args.first().and_then(id_of);
        let entry = cx.entry().to_owned();
        cx.commands.run(move |world| {
            let done = with_streaming(world, |world, s| match stack {
                Some(stack) if !absent(s, stack) => s.wield(world, stack),
                Some(stack) => Err(format!("the stack {stack:#x} is absent")),
                None => Err("no stack".to_owned()),
            });
            match done {
                Some(Ok(())) => {}
                Some(Err(e)) => log::warn!("`wield` in `{entry}` did nothing: {e}"),
                None => log::warn!("`wield` in `{entry}` did nothing: no world is loaded"),
            }
        });
    }));
    logic.effect("stow", vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx| {
        let stack = args.first().and_then(id_of);
        deferred(cx, "stow", move |world, s, _| {
            let stack = stack.ok_or_else(|| "no stack".to_owned())?;
            if absent(s, stack) {
                return Err(format!("the stack {stack:#x} is absent"));
            }
            s.stow(world, stack);
            Ok(())
        });
    }));
}

#[cfg(test)]
mod tests;
