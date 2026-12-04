//! Combat's query functions and effect types (ENG-CMB, Content interface): `hostile`,
//! `in_combat`, `provoke`, `calm`, and `noise`.

use std::rc::Rc;

use mudwright_content::{LogicRegistry, RunValue, Type};
use mudwright_ecs::Transform;

use super::perception::{hostile, live, position, send_noise};
use super::tracking::{CombatState, Combatant, add_opponent, calm};
use crate::access::{exists, id_of, read_as};
use crate::effects::{EffectFn, LogicFns, QueryFn};
use crate::npc::Npc;

/// The persistent ID of the `i`th argument, if it is an entity.
fn arg(args: &[RunValue], i: usize) -> Option<u64> {
    args.get(i).and_then(id_of)
}

/// Whether the entity exists, or else a warning that the effect did nothing.
fn present(world: &mudwright_ecs::World, id: u64, effect: &str) -> bool {
    let here = exists(world, id);
    if !here {
        log::warn!("`{effect}` did nothing: the entity {id:#x} is absent");
    }
    here
}

/// Registers combat's query functions and effect types.
pub fn register_combat_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    let mut query = |name: &str, params: Vec<Type>, f: QueryFn| {
        logic.query(name, params, Type::Bool);
        fns.queries.push(f);
    };
    query(
        "hostile",
        vec![Type::Entity, Type::Entity],
        Rc::new(|world, args| {
            let (Some(from), Some(to)) = (arg(args, 0), arg(args, 1)) else {
                return RunValue::Bool(false);
            };
            RunValue::Bool(exists(world, from) && exists(world, to) && hostile(world, from, to))
        }),
    );
    query(
        "in_combat",
        vec![Type::Entity],
        Rc::new(|world, args| {
            let state = arg(args, 0)
                .and_then(|id| read_as::<Combatant>(world, id, "combatant"))
                .map(|c| c.state());
            RunValue::Bool(matches!(
                state,
                Some(CombatState::Fighting | CombatState::Searching)
            ))
        }),
    );
    let mut effect = |name: &str, params: Vec<Type>, f: EffectFn| {
        logic.effect(name, params);
        fns.effects.push(f);
    };
    effect(
        "provoke",
        vec![Type::Entity, Type::Entity],
        Rc::new(|args, cx| {
            let (Some(npc), Some(to)) = (arg(args, 0), arg(args, 1)) else {
                return;
            };
            if !present(cx.world, npc, "provoke")
                || !present(cx.world, to, "provoke")
                || !hostile(cx.world, npc, to)
            {
                return;
            }
            let at = position(cx.world, to)
                .or_else(|| read_as::<Transform>(cx.world, to, "transform").map(|t| t.translation));
            cx.commands.run(move |world| {
                if let (Some(e), Some(at)) = (live(world, npc), at)
                    && world.has::<Npc>(e)
                {
                    add_opponent(world, e, to, at);
                }
            });
        }),
    );
    effect(
        "calm",
        vec![Type::Entity],
        Rc::new(|args, cx| {
            let Some(npc) = arg(args, 0) else {
                return;
            };
            if !present(cx.world, npc, "calm") {
                return;
            }
            cx.commands.run(move |world| {
                if let Some(e) = live(world, npc) {
                    calm(world, e);
                }
            });
        }),
    );
    effect(
        "noise",
        vec![Type::Entity, Type::Float],
        Rc::new(|args, cx| {
            let Some(id) = arg(args, 0) else {
                return;
            };
            let radius = match args.get(1) {
                Some(RunValue::Float(r)) => *r as f32,
                Some(RunValue::Int(r)) => *r as f32,
                _ => return,
            };
            if !present(cx.world, id, "noise") {
                return;
            }
            if let Some(at) = position(cx.world, id) {
                send_noise(cx.world, at, radius, id);
            }
        }),
    );
}
