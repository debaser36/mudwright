//! Deferred effects in saves.

use mudwright_core::serial::{EntryRef, PersistentId, Value};
use mudwright_core::serial_struct;
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Transform, World};

use super::*;
use crate::area::AreaTable;
use crate::check::{Current, Declared, resolve};
use crate::effects::{Effect, EffectCx, EffectQueue, EffectTypes, install_effects, queue_effect};
use crate::savefile::BuildInfo;
use crate::stream::Streaming;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Tally { pub total: i64, pub log: Vec<i64> }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Add { pub n: i64, pub then: i64 }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Heal { pub who: PersistentId }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Hp { pub v: i64 }
}

/// Adds `n` to the tally, then queues another of `then` for the next tick, if not zero.
fn add(p: &Add, cx: &mut EffectCx<'_, '_>) {
    let mut t = cx.world.resource_mut::<Tally>();
    t.total += p.n;
    t.log.push(p.n);
    drop(t);
    if p.then != 0 {
        cx.queue(Effect::typed(
            "quest:q",
            "add",
            Add { n: p.then, then: 0 },
            add,
        ));
    }
}

fn heal(p: &Heal, cx: &mut EffectCx<'_, '_>) {
    let target = cx
        .world
        .query::<(mudwright_ecs::Entity, &crate::stream::Persistent)>()
        .find(|(_, id)| id.0 == p.who.0)
        .map(|(e, _)| e);
    if let Some(e) = target {
        cx.commands.insert(e, Hp { v: 100 });
    }
}

fn sim() -> (World, Schedule) {
    let mut world = World::new();
    let mut b = ScheduleBuilder::new();
    install_effects(&mut world, &mut b);
    crate::stream::register_components(&mut world);
    world.register_serial::<Hp>("hp");
    world.register_serial_resource(
        "tally",
        Tally {
            total: 0,
            log: Vec::new(),
        },
    );
    let mut types = EffectTypes::default();
    types.register::<Add>("add", add);
    types.register::<Heal>("heal", heal);
    world.insert_resource(types);
    b.add(Phase::Tick, "starter", |world, cx| {
        if cx.last_run() == 0 {
            queue_effect(
                world,
                cx,
                Effect::typed("quest:q", "add", Add { n: 1, then: 10 }, add),
            );
        }
    });
    world.end_startup();
    let schedule = b.build(&mut world);
    (world, schedule)
}

fn tick(world: &mut World, schedule: &mut Schedule) {
    for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
        schedule.run_phase(world, phase);
    }
}

fn round_trip(world: &World) -> (World, Schedule, Vec<String>) {
    let streaming = Streaming::new(AreaTable::default(), Default::default());
    let state = capture(world, &streaming, "vale", 0);
    let schema = schema_of(world);
    let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
    let (mut w2, s2) = sim();
    let mut st2 = Streaming::new(AreaTable::default(), Default::default());
    let warnings = install(&decoded, &mut w2, &mut st2, &AreaTable::default());
    (w2, s2, warnings)
}

// req: ENG-LOOP-023
#[test]
fn the_deferred_queue_survives_a_save_and_load() {
    // Without a save: the second effect applies in the second tick.
    let (mut a, mut sa) = sim();
    tick(&mut a, &mut sa);
    tick(&mut a, &mut sa);
    // With a save after the first tick, and a load before the second.
    let (mut b, mut sb) = sim();
    tick(&mut b, &mut sb);
    assert_eq!(b.resource::<EffectQueue>().deferred_len(), 1);
    let (mut c, mut sc, warnings) = round_trip(&b);
    assert!(warnings.is_empty(), "{warnings:?}");
    // The loaded world doesn't start the chain again: its starter already ran in the save.
    c.resource_mut::<Tally>().total = b.resource::<Tally>().total;
    sc.run_phase(&mut c, Phase::PreTick);
    assert_eq!(c.resource::<Tally>().total, a.resource::<Tally>().total);
    let _ = &mut sb;
}

// req: ENG-SAVE-015
#[test]
fn a_deferred_effect_whose_entry_is_gone_drops_and_the_rest_apply_in_order() {
    let (world, _) = sim();
    let mut state = WorldState {
        region: "vale".to_owned(),
        ..WorldState::default()
    };
    for (entry, n) in [("quest:a", 1), ("quest:removed", 2), ("quest:c", 3)] {
        state.effects.push(SavedEffect {
            name: "add".to_owned(),
            entry: entry.to_owned(),
            params: Add { n, then: 0 }.to_value(),
        });
    }
    let mut tables = std::collections::BTreeMap::new();
    tables.insert("vale".to_owned(), AreaTable::default());
    let exists = |e: &EntryRef| e.id != "removed";
    let warnings = resolve(
        &mut state,
        &Current {
            build: &BuildInfo {
                game_id: "t".to_owned(),
                save_version: 1,
                oldest_supported: 1,
            },
            schema: &schema_of(&world),
            tables: &tables,
            entry_exists: &exists,
            variables: &Vec::<Declared>::new(),
            mods: &[],
            migrations: &[],
            lazy: false,
        },
    )
    .unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let (mut w, mut s) = sim();
    let mut st = Streaming::new(AreaTable::default(), Default::default());
    install(&state, &mut w, &mut st, &AreaTable::default());
    s.run_phase(&mut w, Phase::PreTick);
    assert_eq!(w.resource::<Tally>().log, [1, 3]);
}

// req: ENG-SAVE-042
#[test]
fn an_effect_type_whose_parameters_changed_drops_its_effects_with_one_warning() {
    let (world, _) = sim();
    let mut state = WorldState {
        region: "vale".to_owned(),
        ..WorldState::default()
    };
    for n in [1, 2] {
        state.effects.push(SavedEffect {
            name: "add".to_owned(),
            entry: "quest:a".to_owned(),
            params: Value::Struct(vec![("n".to_owned(), Value::I64(n))]),
        });
    }
    // The save's `add` had one parameter; this build's has two.
    let mut saved_schema = schema_of(&world);
    for e in &mut saved_schema {
        if e.name == "add" {
            e.ty = mudwright_core::serial::FieldType::Struct(vec![(
                "n".to_owned(),
                mudwright_core::serial::FieldType::I64,
            )]);
        }
    }
    let warnings = match_to_build(&mut state, &saved_schema, &schema_of(&world));
    assert!(state.effects.is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("`add`"));
}

// req: ENG-SAVE-041
#[test]
fn a_saved_effect_names_its_entity_by_persistent_id() {
    let (mut world, _) = sim();
    let npc = world.spawn();
    world.insert(npc, crate::stream::Persistent(42));
    world.insert(npc, Transform::IDENTITY);
    {
        let mut q = world.resource_mut::<EffectQueue>();
        q.restore(vec![Effect::typed(
            "quest:q",
            "heal",
            Heal {
                who: PersistentId(42),
            },
            heal,
        )]);
    }
    let streaming = Streaming::new(AreaTable::default(), Default::default());
    let state = capture(&world, &streaming, "vale", 0);
    let schema = schema_of(&world);
    let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
    // New entities take the NPC's old runtime slot before loading.
    let (mut w2, mut s2) = sim();
    let strangers: Vec<_> = (0..3).map(|_| w2.spawn()).collect();
    let target = w2.spawn();
    w2.insert(target, crate::stream::Persistent(42));
    w2.insert(target, Transform::IDENTITY);
    let mut st = Streaming::new(AreaTable::default(), Default::default());
    install(&decoded, &mut w2, &mut st, &AreaTable::default());
    s2.run_phase(&mut w2, Phase::PreTick);
    assert_eq!(w2.get::<Hp>(target).map(|h| h.v), Some(100));
    assert!(strangers.iter().all(|e| w2.get::<Hp>(*e).is_none()));
}

// req: ENG-SAVE-054
#[test]
fn a_loaded_world_with_a_queued_effect_gives_the_saved_body_bytes() {
    let (mut b, mut sb) = sim();
    tick(&mut b, &mut sb);
    assert_eq!(b.resource::<EffectQueue>().deferred_len(), 1);
    let body = |w: &World| {
        let streaming = Streaming::new(AreaTable::default(), Default::default());
        encode_body(&capture(w, &streaming, "vale", 0), &schema_of(w)).unwrap()
    };
    let (c, _, warnings) = round_trip(&b);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(c.resource::<EffectQueue>().deferred_len(), 1);
    assert_eq!(body(&c), body(&b));
}

// req: ENG-SAVE-021
#[test]
fn loading_one_save_twice_gives_identical_runs() {
    // Scaled: the effect chain, not the benchmark scene's NPCs and combat.
    let (mut b, mut sb) = sim();
    tick(&mut b, &mut sb);
    let run = || {
        let (mut c, mut sc, warnings) = round_trip(&b);
        assert!(warnings.is_empty(), "{warnings:?}");
        for _ in 0..600 {
            tick(&mut c, &mut sc);
        }
        let streaming = Streaming::new(AreaTable::default(), Default::default());
        encode_body(&capture(&c, &streaming, "vale", 0), &schema_of(&c)).unwrap()
    };
    let (first, second) = (run(), run());
    assert_eq!(first, second);
}
