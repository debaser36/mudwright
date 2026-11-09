use mudwright_content::RunValue;
use mudwright_core::math::Vec3;
use mudwright_core::serial::PersistentId;
use mudwright_core::serial_struct;
use mudwright_ecs::{Transform, World};

use super::*;
use crate::ids::placed_id;
use crate::stream::{Resolved, Slice};
use crate::testkit::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Health {
        pub current: f32,
    }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Target {
        pub who: PersistentId,
    }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Clock {
        pub minutes: u64,
    }
}

fn register(w: &mut World) {
    w.register_serial::<Health>("health");
    w.register_serial::<Target>("target");
    w.register_serial_resource("clock", Clock { minutes: 0 });
}

const YARD: &str = "{ id = \"guard\", position = [1, 0, 0] }, { id = \"statue\", position = [2, 0, 0] }, { id = \"crate\", position = [3, 0, 0] }";

fn yard() -> String {
    place("yard", 0.0, "load_distance = 50\n", YARD, "tex/other")
}

fn loaded(content: &str) -> Fixture {
    let mut f = Fixture::new_with(content, register);
    f.update(0.0);
    f.settle();
    f
}

fn live(f: &Fixture, id: u64) -> mudwright_ecs::Entity {
    match f.streaming.resolve(id) {
        Resolved::Live(e) => e,
        other => panic!("{id:#x}: {other:?}"),
    }
}

fn bytes(f: &Fixture) -> Vec<u8> {
    let state = capture(&f.world, &f.streaming, "vale", 0);
    encode_body(&state, &schema_of(&f.world)).unwrap()
}

/// Saves the fixture's world, and loads it into a new fixture of `content`.
fn round_trip(f: &Fixture, content: &str) -> (Fixture, WorldState) {
    let schema = schema_of(&f.world);
    let state = capture(&f.world, &f.streaming, "vale", 0);
    let body = encode_body(&state, &schema).unwrap();
    let decoded = decode_body(&body, &schema).unwrap();
    assert_eq!(decoded, state);
    let mut g = Fixture::new_with(content, register);
    let table = g.tables["vale"].clone();
    let warnings = install(&decoded, &mut g.world, &mut g.streaming, &table);
    assert!(warnings.is_empty(), "{warnings:?}");
    g.update(0.0);
    g.settle();
    (g, decoded)
}

// req: ENG-SAVE-001, ENG-SAVE-030, ENG-SAVE-007
#[test]
fn a_save_holds_only_what_differs_from_content() {
    let mut f = loaded(&yard());
    let guard = placed_id("yard", "guard");
    f.world.insert(live(&f, guard), Health { current: 30.0 });
    let state = capture(&f.world, &f.streaming, "vale", 0);
    let records: Vec<&EntityRecord> = state.entities().collect();
    assert_eq!(records.len(), 1, "only the guard: {records:?}");
    assert_eq!(records[0].id, guard);
    let names: Vec<&str> = records[0]
        .components
        .iter()
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(names, ["health"], "the unchanged transform isn't held");
    assert!(
        state.area_record.is_empty(),
        "held by its own area: no entry"
    );
}

// req: ENG-SAVE-002, ENG-SAVE-003
#[test]
fn on_load_unsaved_components_come_from_current_content_and_saved_ones_stay() {
    let mut f = loaded(&yard());
    let (guard, statue) = (placed_id("yard", "guard"), placed_id("yard", "statue"));
    f.world.insert(live(&f, guard), Health { current: 30.0 });
    let moved = Transform::from_translation(Vec3::new(9.0, 0.0, 0.0));
    f.world.teleport(live(&f, statue), moved);
    // Content changes after the save: both entities move in the file.
    let patched = yard()
        .replace(
            "{ id = \"guard\", position = [1, 0, 0] }",
            "{ id = \"guard\", position = [5, 0, 0] }",
        )
        .replace(
            "{ id = \"statue\", position = [2, 0, 0] }",
            "{ id = \"statue\", position = [6, 0, 0] }",
        );
    let (g, _) = round_trip(&f, &patched);
    let tr = |id| g.world.get::<Transform>(live(&g, id)).unwrap().translation;
    assert_eq!(
        tr(guard).x,
        5.0,
        "the guard's transform wasn't saved: content's new one"
    );
    assert_eq!(tr(statue).x, 9.0, "the statue's saved transform stays");
    assert_eq!(
        g.world.get::<Health>(live(&g, guard)).map(|h| h.clone()),
        Some(Health { current: 30.0 })
    );
}

// req: ENG-SAVE-031
#[test]
fn a_component_lost_at_run_time_stays_off() {
    let mut f = loaded(&yard());
    let guard = placed_id("yard", "guard");
    let e = live(&f, guard);
    f.world.insert(e, Health { current: 30.0 });
    // Unloading stores it; the stored state names what it lost relative to content.
    f.update(500.0);
    f.settle();
    f.streaming
        .extras
        .get_mut(&guard)
        .unwrap()
        .lost
        .push("target".to_owned());
    let (g, state) = round_trip(&f, &yard());
    let rec = state.entities().find(|r| r.id == guard).unwrap();
    assert_eq!(rec.lost, ["target"]);
    assert!(g.world.get::<Target>(live(&g, guard)).is_none());
}

// req: ENG-SAVE-043
#[test]
fn equal_world_states_give_equal_body_bytes_live_or_stored() {
    let mut f = loaded(&yard());
    let guard = placed_id("yard", "guard");
    f.world.insert(live(&f, guard), Health { current: 30.0 });
    f.world.teleport(
        live(&f, guard),
        Transform::from_translation(Vec3::new(4.0, 0.0, 0.0)),
    );
    let live_bytes = bytes(&f);
    // The same state with the area unloaded: everything stored.
    f.update(500.0);
    f.settle();
    assert_eq!(bytes(&f), live_bytes);
}

// req: ENG-SAVE-006
#[test]
fn the_destroyed_record_holds_placed_ids_only() {
    let mut f = loaded(&yard());
    let statue = placed_id("yard", "statue");
    f.streaming.destroy(&mut f.world, statue);
    let arrow = 77;
    f.streaming.spawn_at(
        &mut f.world,
        arrow,
        Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
    );
    f.streaming.destroy(&mut f.world, arrow);
    let state = capture(&f.world, &f.streaming, "vale", 100);
    assert_eq!(state.destroyed, BTreeSet::from([statue]));
}

// req: ENG-SAVE-027, ENG-SAVE-054, ENG-SAVE-068
#[test]
fn a_loaded_state_equals_the_saved_one_before_any_tick() {
    let mut f = loaded(&yard());
    let guard = placed_id("yard", "guard");
    f.world.insert(live(&f, guard), Health { current: 30.0 });
    f.world.resource_mut::<Clock>().minutes = 999;
    let mut vars = crate::effects::WorldVars::default();
    vars.0
        .insert("quest.smith.tries".to_owned(), RunValue::Int(3));
    f.world.insert_resource(vars);
    let before = capture(&f.world, &f.streaming, "vale", 5);
    let (g, _) = round_trip(&f, &yard());
    let after = capture(&g.world, &g.streaming, "vale", 5);
    assert_eq!(after, before);
    assert_eq!(after.region, "vale");
    assert_eq!(g.world.resource::<Clock>().minutes, 999);
    assert_eq!(
        g.world.resource::<crate::effects::WorldVars>().0["quest.smith.tries"],
        RunValue::Int(3)
    );
}

// req: ENG-SAVE-044, ENG-ARCH-016
#[test]
fn references_and_the_hierarchy_survive_a_round_trip() {
    let content = place(
        "yard",
        0.0,
        "load_distance = 50\n",
        "{ id = \"npc\", position = [1, 0, 0] }, { id = \"rival\", position = [2, 0, 0] }, { id = \"hand\", position = [1, 1, 0], parent = \"npc\" }",
        "tex/other",
    );
    let mut f = loaded(&content);
    let (npc, rival, hand) = (
        placed_id("yard", "npc"),
        placed_id("yard", "rival"),
        placed_id("yard", "hand"),
    );
    f.world.insert(
        live(&f, npc),
        Target {
            who: PersistentId(rival),
        },
    );
    // A sword spawned during play, parented to the NPC's hand.
    let sword = 501;
    let s = f.streaming.spawn_at(
        &mut f.world,
        sword,
        Transform::from_translation(Vec3::new(1.0, 1.0, 0.0)),
    );
    f.world.attach(s, live(&f, hand));
    let (g, _) = round_trip(&f, &content);
    let target = g.world.get::<Target>(live(&g, npc)).unwrap().who;
    assert_eq!(
        g.streaming.resolve(target.0),
        Resolved::Live(live(&g, rival))
    );
    assert_eq!(g.world.parent(live(&g, sword)), Some(live(&g, hand)));
}

// req: ENG-SAVE-045
#[test]
fn a_child_of_an_entity_without_a_persistent_id_loads_detached_where_it_was() {
    let mut f = loaded(&yard());
    let guard = placed_id("yard", "guard");
    let anchor = f.world.spawn();
    f.world.insert(
        anchor,
        Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
    );
    f.world.attach(live(&f, guard), anchor);
    // Propagation gives the guard its world transform: the anchor's plus its own.
    let mut b = mudwright_ecs::ScheduleBuilder::new();
    mudwright_ecs::add_transform_propagation(&mut b);
    let mut schedule = b.build(&mut f.world);
    schedule.run_phase(&mut f.world, mudwright_ecs::Phase::PostTick);
    let (g, state) = round_trip(&f, &yard());
    assert_eq!(
        state.entities().find(|r| r.id == guard).unwrap().parent,
        None
    );
    let e = live(&g, guard);
    assert!(g.world.parent(e).is_none());
    assert_eq!(g.world.get::<Transform>(e).unwrap().translation.x, 11.0);
}

// req: ENG-SAVE-055
#[test]
fn the_player_region_held_and_carried_entities_load_intact() {
    let mut f = loaded(&yard());
    let player = f.streaming.spawn_player(
        &mut f.world,
        1,
        Transform::from_translation(Vec3::new(30.0, 0.0, 0.0)),
    );
    f.world.insert(player, Health { current: 12.0 });
    let crate_id = placed_id("yard", "crate");
    f.streaming.carry(&mut f.world, crate_id, 1);
    // A wanderer beside the player in the wilderness, held by the region.
    let wanderer = 900;
    f.streaming.spawn_at(
        &mut f.world,
        wanderer,
        Transform::from_translation(Vec3::new(31.0, 0.0, 0.0)),
    );
    f.update(200.0);
    f.settle();
    f.streaming.check_holders(&mut f.world);
    assert_eq!(
        f.streaming.holder(wanderer),
        Some(crate::holder::Holder::Region)
    );
    let (g, _) = round_trip(&f, &yard());
    let p = live(&g, 1);
    assert_eq!(
        g.world.get::<Health>(p).map(|h| h.clone()),
        Some(Health { current: 12.0 })
    );
    assert!(matches!(g.streaming.resolve(wanderer), Resolved::Live(_)));
    assert_eq!(g.world.parent(live(&g, crate_id)), Some(p), "carried along");
}

// req: ENG-SAVE-057
#[test]
fn a_persistent_child_stores_and_spawns_with_its_parent() {
    let content = place(
        "yard",
        0.0,
        "load_distance = 50\n",
        "{ id = \"cart\", position = [1, 0, 0] }, { id = \"wheel\", position = [1, 0, 1], parent = \"cart\" }",
        "tex/other",
    );
    let mut f = loaded(&content);
    let (cart, wheel) = (placed_id("yard", "cart"), placed_id("yard", "wheel"));
    f.world.insert(live(&f, wheel), Health { current: 1.0 });
    f.update(500.0);
    f.streaming.step(&mut f.world, &f.assets, Slice::Unlimited);
    assert!(!matches!(f.streaming.resolve(cart), Resolved::Live(_)));
    assert!(!matches!(f.streaming.resolve(wheel), Resolved::Live(_)));
    f.update(0.0);
    f.settle();
    assert_eq!(f.world.parent(live(&f, wheel)), Some(live(&f, cart)));
}

// req: ENG-SAVE-078
#[test]
fn an_entity_with_a_parent_and_a_carrier_follows_its_carrier() {
    let content = place(
        "yard",
        0.0,
        "load_distance = 50\n",
        "{ id = \"npc\", position = [5, 0, 0] }, { id = \"lamp\", position = [6, 0, 0] }",
        "tex/other",
    );
    let mut f = loaded(&content);
    let player = f.streaming.spawn_player(
        &mut f.world,
        1,
        Transform::from_translation(Vec3::new(0.0, 0.0, 0.0)),
    );
    let (npc, lamp) = (placed_id("yard", "npc"), placed_id("yard", "lamp"));
    f.streaming.carry(&mut f.world, lamp, 1);
    // Carried by the player, but parented to the NPC.
    f.world.detach(live(&f, lamp));
    f.world.attach(live(&f, lamp), live(&f, npc));
    let mut b = mudwright_ecs::ScheduleBuilder::new();
    mudwright_ecs::add_transform_propagation(&mut b);
    let mut schedule = b.build(&mut f.world);
    f.world.teleport(
        live(&f, lamp),
        Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
    );
    schedule.run_phase(&mut f.world, mudwright_ecs::Phase::PostTick);
    // The NPC's area unloads; the lamp stays with the player, not stored.
    f.world.teleport(
        player,
        Transform::from_translation(Vec3::new(500.0, 0.0, 0.0)),
    );
    f.update(500.0);
    f.settle();
    assert!(!matches!(f.streaming.resolve(npc), Resolved::Live(_)));
    let l = live(&f, lamp);
    assert!(f.world.parent(l).is_none() || f.world.parent(l) == Some(player));
    // Saved while parented to the NPC: detached, at its world transform.
    let mut g = loaded(&content);
    g.streaming
        .spawn_player(&mut g.world, 1, Transform::IDENTITY);
    g.streaming.carry(&mut g.world, lamp, 1);
    g.world.detach(live(&g, lamp));
    g.world.attach(live(&g, lamp), live(&g, npc));
    let mut b = mudwright_ecs::ScheduleBuilder::new();
    mudwright_ecs::add_transform_propagation(&mut b);
    let mut schedule = b.build(&mut g.world);
    g.world.teleport(
        live(&g, lamp),
        Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
    );
    schedule.run_phase(&mut g.world, mudwright_ecs::Phase::PostTick);
    let state = capture(&g.world, &g.streaming, "vale", 0);
    let rec = state.entities().find(|r| r.id == lamp).unwrap();
    assert_eq!((rec.parent, rec.carrier), (None, Some(1)));
    let t = rec
        .components
        .iter()
        .find(|(n, _)| n == "transform")
        .unwrap();
    assert_eq!(
        Transform::from_value(&t.1).unwrap().translation.x,
        6.0,
        "5 + 1: the world transform"
    );
}

// req: ENG-SAVE-056, ENG-WORLD-024
#[test]
fn a_save_on_any_frame_of_a_sliced_spawn_or_unload_holds_each_entity_once() {
    let many: Vec<String> = (0..5000)
        .map(|i| {
            format!(
                "{{ id = \"e{i}\", position = [{}, 0, {}] }}",
                i % 70,
                i / 70
            )
        })
        .collect();
    let content = place(
        "town",
        0.0,
        "load_distance = 200\n",
        &many.join(", "),
        "tex/other",
    );
    let mut f = Fixture::new_with(&content, register);
    f.update(0.0);
    // Every entity carries a changed component, so each one is in every save.
    let check = |f: &Fixture| {
        let state = capture(&f.world, &f.streaming, "vale", 0);
        let ids: Vec<u64> = state.entities().map(|r| r.id).collect();
        let unique: BTreeSet<u64> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "an entity twice");
        ids.len()
    };
    for _ in 0..1000 {
        mudwright_assets::step2(&mut f.pool, &mut f.assets);
        if f.pool.pending() == 0 {
            break;
        }
        f.pool.wait_for_results(1);
    }
    mudwright_assets::step2(&mut f.pool, &mut f.assets);
    let mut frames = 0;
    while f.streaming.stage("town") != Some(crate::stream::AreaStage::Loaded) {
        f.streaming.step(
            &mut f.world,
            &f.assets,
            Slice::Budget(std::time::Duration::from_micros(300)),
        );
        for e in f.streaming.live_in("town") {
            let ent = live(&f, e);
            if f.world.get::<Health>(ent).is_none() {
                f.world.insert(ent, Health { current: 1.0 });
            }
        }
        check(&f);
        frames += 1;
    }
    assert!(frames > 1);
    assert_eq!(check(&f), 5000);
    // And every frame of the unload.
    f.update(1000.0);
    while f.streaming.stage("town").is_some() {
        f.streaming.step(
            &mut f.world,
            &f.assets,
            Slice::Budget(std::time::Duration::from_micros(300)),
        );
        assert_eq!(check(&f), 5000);
    }
}

// req: ENG-SAVE-022, ENG-SAVE-004
#[test]
fn capture_grows_with_changes_not_with_stored_state() {
    let mut f = Fixture::new_with(&yard(), register);
    // A million area-record entries in stored state.
    for i in 0..1_000_000u64 {
        f.streaming.store(
            10_000 + i,
            "yard",
            Transform::from_translation(Vec3::new(i as f32 % 100.0, 0.0, 0.0)),
        );
    }
    // The first capture brings the shared records up to date: work that, in play, happens
    // spread over the unload slices that stored the entities.
    let state = capture_shared(&f.world, &f.streaming, "vale", 0).into_state();
    assert_eq!(state.entities().count(), 1_000_000);
    // A save point after a few changes: its main-thread work doesn't visit stored state.
    for i in 0..10u64 {
        f.streaming.store(
            10_000 + i,
            "yard",
            Transform::from_translation(Vec3::new(5.0, 1.0, 0.0)),
        );
    }
    let start = std::time::Instant::now();
    let captured = capture_shared(&f.world, &f.streaming, "vale", 0);
    let main_thread = start.elapsed();
    eprintln!("capture with 1,000,000 stored entries: {main_thread:?} on the main thread");
    // Generous here; the 10 ms budget is measured on the reference machine.
    assert!(
        main_thread < std::time::Duration::from_millis(100),
        "{main_thread:?}"
    );
    let state = captured.into_state();
    let moved = state.entities().find(|r| r.id == 10_000).unwrap();
    let t = moved
        .components
        .iter()
        .find(|(n, _)| n == "transform")
        .unwrap();
    assert_eq!(Transform::from_value(&t.1).unwrap().translation.y, 1.0);
}
