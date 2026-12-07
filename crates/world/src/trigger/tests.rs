use std::rc::Rc;
use std::sync::Arc;

use mudwright_assets::{AssetId, CookedAsset};
use mudwright_content::{Names, Scope, compile_effect, parse_effect};
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder};
use mudwright_physics::{Layers, MovementIntent};

use super::*;
use crate::access::lend;
use crate::effects::{
    LogicFns, SharedLogic, apply_ui, content_effects, install_effects, register_world_effects,
};
use crate::ids::placed_id;
use crate::npc::{FullySimulated, Inert, Npc};
use crate::physics::scenery_tests::{model, pump, shape};
use crate::physics::{load_body_collision, register_physics};
use crate::place::NoBounds;
use crate::state::{WorldState, capture, decode_body, encode_body, install, schema_of};
use crate::testkit::*;

const TICK: f32 = 1.0 / 60.0;
const PLAYER: u64 = 1;

serial_struct! {
    /// Stands in for a quest item: an entity holding it has this component.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct QuestKey {}
}

/// What the test content's `log(entity, n)` effects ran: the entity's ID and the number.
#[derive(Default)]
struct Fired(Vec<(u64, i64)>);

/// The engine's world effects, `log(entity, n)`, and `holds_key(entity)`.
fn logic() -> (LogicRegistry, LogicFns) {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_world_effects(&mut logic, &mut fns);
    logic.effect("log", vec![Type::Entity, Type::Int]);
    fns.effects.push(Rc::new(|args, cx| {
        let id = args.first().and_then(id_of).unwrap_or(0);
        let n = match args.get(1) {
            Some(RunValue::Int(n)) => *n,
            _ => -1,
        };
        if let Some(mut f) = cx.world.try_resource_mut::<Fired>() {
            f.0.push((id, n));
        }
    }));
    logic.query("holds_key", vec![Type::Entity], Type::Bool);
    fns.queries.push(Rc::new(|world, args| {
        let id = args.first().and_then(id_of);
        RunValue::Bool(id.is_some_and(|id| crate::access::read(world, id, "quest_key").is_some()))
    }));
    (logic, fns)
}

/// A static floor whose top is at height 0.
fn floor(w: &mut PhysicsWorld) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("floor.glb"),
    };
    let shape = Shape::Box {
        half_extents: Vec3::new(30.0, 0.1, 30.0),
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        shape,
        Layer::WORLD,
        owner,
    ))
    .unwrap();
}

/// A trigger entity named `name` at `x`, a 2 × 4 × 2 m box standing on the floor, whose
/// enter logs `enter` and exit logs `exit` with the entity, and with `extra` fields.
fn trigger(name: &str, x: f32, extra: &str, enter: i64, exit: i64) -> String {
    format!(
        "{{ id = \"{name}\", position = [{x}, 1, 0], components = {{ trigger = {{ shape = \"box\", size = [2, 4, 2]{extra}, enter = ['log(other, {enter})'], exit = ['log(other, {exit})'] }} }} }}"
    )
}

/// The place `yard` holding `entities`.
fn yard(entities: &[String]) -> String {
    place("yard", 0.0, "", &entities.join(", "), "tex/shared")
}

/// The place `yard` with one trigger, `gate`, at the origin: enter logs 1, exit 2.
fn gate(extra: &str) -> String {
    yard(&[trigger("gate", 0.0, extra, 1, 2)])
}

/// A world with the test content, physics over a floor, and effects, loaded around the
/// origin; with `state`, loaded from that save.
struct Sim {
    f: Fixture,
    schedule: Schedule,
    logic: LogicRegistry,
    fns: Rc<LogicFns>,
}

impl Sim {
    fn new(content: &str) -> Self {
        Self::build(content, None, None)
    }

    /// A world as [`Self::new`] whose package also holds `models`, with physics' own
    /// collision kind.
    fn with_models(content: &str, models: Vec<CookedAsset>) -> Self {
        Self::build(content, None, Some(models))
    }

    fn build(content: &str, state: Option<&WorldState>, models: Option<Vec<CookedAsset>>) -> Self {
        let (logic, fns) = logic();
        let fns = Rc::new(fns);
        let mut b = ScheduleBuilder::new();
        let shared = fns.clone();
        let register = |w: &mut World| {
            w.register_serial::<QuestKey>("quest_key");
            install_effects(w, &mut b);
            let mut p = PhysicsWorld::new(Layers::new(), TICK);
            floor(&mut p);
            register_physics(w, &mut b, p);
            w.insert_resource(SharedLogic(shared));
            w.insert_resource(Fired::default());
        };
        let mut f = match models {
            Some(models) => Fixture::physical_full(content, register, &logic, models, &NoBounds),
            None => Fixture::build(content, register, &logic, None),
        };
        let schedule = b.build(&mut f.world);
        if let Some(state) = state {
            let table = f.tables["vale"].clone();
            let warnings = install(state, &mut f.world, &mut f.streaming, &table);
            assert!(warnings.is_empty(), "{warnings:?}");
        }
        f.update(0.0);
        f.settle();
        Self {
            f,
            schedule,
            logic,
            fns,
        }
    }

    fn tick(&mut self) {
        let schedule = &mut self.schedule;
        lend(&mut self.f.world, &mut self.f.streaming, |w| {
            for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
                schedule.run_phase(w, phase);
            }
        });
    }

    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }

    /// What the content's effects logged since the last call.
    fn fired(&mut self) -> Vec<(u64, i64)> {
        std::mem::take(&mut self.f.world.resource_mut::<Fired>().0)
    }

    fn player(&mut self, x: f32) -> Entity {
        let t = Transform::from_translation(Vec3::new(x, 0.0, 0.0));
        self.f.streaming.spawn_player(&mut self.f.world, PLAYER, t)
    }

    fn npc(&mut self, id: u64, x: f32, full: bool) -> Entity {
        let e = self.f.world.spawn();
        self.f.world.insert(e, Persistent(id));
        self.f
            .world
            .insert(e, Transform::from_translation(Vec3::new(x, 0.0, 0.0)));
        self.f.world.insert(e, Npc);
        if full {
            self.f.world.insert(e, FullySimulated);
        }
        e
    }

    /// Walks `e` along x at 4 m/s for `ticks` ticks, then stops it.
    fn walk(&mut self, e: Entity, dir: f32, ticks: usize) {
        let walk = MovementIntent {
            velocity: Vec3::new(4.0 * dir, 0.0, 0.0),
            ..MovementIntent::default()
        };
        self.f.world.insert(e, walk);
        self.ticks(ticks);
        self.f.world.insert(e, MovementIntent::default());
    }

    fn teleport(&mut self, e: Entity, x: f32) {
        let t = Transform::from_translation(Vec3::new(x, 0.0, 0.0));
        self.f.world.teleport(e, t);
    }

    fn live(&self, name: &str) -> Entity {
        self.f.streaming.entities[&placed_id("yard", name)]
    }

    /// Compiles and applies one effect, as content would.
    fn effect(&mut self, text: &str) {
        let mut names = Names::default();
        for c in self.f.all.values() {
            names
                .entries
                .entry(c.entry.kind.clone())
                .or_default()
                .push(c.entry.id.clone());
            for sub in &c.entry.sub_entries {
                names
                    .sub_entries
                    .entry((c.entry.kind.clone(), c.entry.id.clone()))
                    .or_default()
                    .push(sub.id.clone());
            }
        }
        let c = compile_effect(
            &parse_effect(text).unwrap(),
            &self.logic,
            &names,
            &Scope::default(),
        )
        .unwrap_or_else(|e| panic!("{text}: {}", e.message));
        let effects = content_effects("test", &[c], &self.fns);
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            for e in effects {
                apply_ui(world, e);
            }
        });
    }

    /// Saves the world, and loads the save into a new world of `content`.
    fn round_trip(&self, content: &str) -> Self {
        let schema = schema_of(&self.f.world);
        let state = capture(&self.f.world, &self.f.streaming, "vale", PLAYER + 1);
        let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
        Self::build(content, Some(&decoded), None)
    }
}

// req: ENG-PHYS-020
#[test]
fn walking_through_a_trigger_runs_enter_once_and_exit_once_for_what_it_counts() {
    let mut s = Sim::new(&gate(""));
    let p = s.player(-5.0);
    s.ticks(5);
    assert_eq!(s.fired(), [], "nothing before the trigger");
    s.walk(p, 1.0, 150);
    assert!(s.f.world.get::<Transform>(p).unwrap().translation.x > 3.0);
    s.ticks(30);
    assert_eq!(s.fired(), [(PLAYER, 1), (PLAYER, 2)]);
    // An NPC, which the default condition doesn't count, runs neither.
    let n = s.npc(0x10, -5.0, true);
    s.walk(n, 1.0, 150);
    s.ticks(30);
    assert!(s.f.world.get::<Transform>(n).unwrap().translation.x > 3.0);
    assert_eq!(s.fired(), []);
}

// req: ENG-PHYS-020
#[test]
fn a_trigger_shaped_by_a_model_s_collision_runs_enter_once_and_exit_once() {
    // The arch's collision: a 2 × 4 × 2 m box, as the gate's.
    let arch = shape(
        Pose::IDENTITY,
        Shape::Box {
            half_extents: Vec3::new(1.0, 2.0, 1.0),
        },
    );
    let gate = "{ id = \"gate\", position = [0, 1, 0], components = { trigger = { shape = \"asset\", asset = \"models/arch\", enter = ['log(other, 1)'], exit = ['log(other, 2)'] } } }";
    let mut s = Sim::with_models(&yard(&[gate.to_owned()]), model("models/arch", arch).into());
    let g = s.live("gate");
    // No sensor until the arch's collision is loaded.
    s.tick();
    assert!(!s.f.world.resource::<Physics>().triggers.contains_key(&g));
    for _ in 0..2 {
        load_body_collision(&mut s.f.world, &s.f.streaming, &mut s.f.assets);
        pump(&mut s.f);
    }
    s.tick();
    let physics = s.f.world.resource::<Physics>();
    assert!(physics.triggers[&g].body.is_some());
    drop(physics);
    let p = s.player(-5.0);
    s.ticks(5);
    s.walk(p, 1.0, 150);
    assert!(s.f.world.get::<Transform>(p).unwrap().translation.x > 3.0);
    s.ticks(30);
    assert_eq!(s.fired(), [(PLAYER, 1), (PLAYER, 2)]);
}

// req: ENG-PHYS-043
#[test]
fn a_counted_entity_teleported_out_or_despawning_inside_runs_exit_once() {
    let coin = "{ id = \"coin\", position = [0.3, 0.5, 0.3], defines = \"coin\" }";
    let content = format!(
        "[[item]]\nid = \"coin\"\nname = \"Coin\"\nmesh = \"items/coin\"\n\n{}",
        yard(&[
            trigger("gate", 0.0, ", condition = \"true\"", 1, 2),
            coin.to_owned()
        ])
    );
    let mut s = Sim::new(&content);
    let p = s.player(-5.0);
    s.walk(p, 1.0, 75);
    assert_eq!(s.fired(), [(PLAYER, 1)]);
    s.teleport(p, 20.0);
    s.ticks(30);
    assert_eq!(s.fired(), [(PLAYER, 2)]);
    let n = s.npc(0x10, 0.0, true);
    s.ticks(5);
    assert_eq!(s.fired(), [(0x10, 1)]);
    s.f.world.despawn(n);
    s.ticks(30);
    assert_eq!(
        s.fired(),
        [(0x10, 2)],
        "exit runs once, naming the gone NPC"
    );
    // An item that spawned with the area inside it: its body comes once its collision has
    // loaded, without an enter.
    let coin = s.live("coin");
    let parts = vec![(
        Pose::IDENTITY,
        Shape::Box {
            half_extents: Vec3::splat(0.1),
        },
    )];
    let collision = crate::physics::BodyCollision {
        asset: AssetId::of("items/coin#collision"),
        parts: parts.into(),
        surface: None,
    };
    s.f.world.insert(coin, collision);
    s.ticks(30);
    assert!(s.f.world.resource::<Physics>().loose_body(coin).is_some());
    assert_eq!(s.fired(), [], "it arrived with its area");
    // Picked up, it runs exit once.
    s.f.world.insert(p, crate::items::Carrier {});
    let id = placed_id("yard", "coin");
    let mut ids = || 1_000;
    s.f.streaming
        .transfer(
            &mut s.f.world,
            &mut ids,
            id,
            crate::inventory::Dest::Carrier(PLAYER),
            1,
        )
        .unwrap();
    s.ticks(30);
    assert_eq!(s.fired(), [(id, 2)]);
}

// req: ENG-PHYS-044
#[test]
fn triggers_entered_in_one_tick_queue_in_persistent_id_order_whatever_their_spawn_order() {
    let names = ["a", "b", "c"];
    let mut by_id: Vec<(u64, i64)> = names
        .iter()
        .zip(1..)
        .map(|(n, i)| (placed_id("yard", n), i))
        .collect();
    by_id.sort_unstable();
    let expected: Vec<(u64, i64)> = by_id.iter().map(|&(_, i)| (PLAYER, i)).collect();
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for run in 0..10 {
        let order = orders[run % orders.len()];
        let list: Vec<String> = order
            .iter()
            .map(|&i| trigger(names[i], 0.0, "", i as i64 + 1, 9))
            .collect();
        let mut s = Sim::new(&yard(&list));
        let p = s.player(-10.0);
        s.ticks(3);
        s.teleport(p, 0.0);
        s.tick();
        assert_eq!(s.fired(), expected, "run {run}, spawn order {order:?}");
    }
}

// req: ENG-PHYS-071
#[test]
fn a_disabled_trigger_or_an_unloaded_one_runs_nothing_for_who_is_inside() {
    let mut s = Sim::new(&gate(""));
    let p = s.player(0.0);
    s.ticks(5);
    assert_eq!(s.fired(), [], "the player spawned inside");
    s.effect("disable_trigger(yard#gate)");
    assert!(s.f.world.has::<TriggerDisabled>(s.live("gate")));
    s.ticks(10);
    s.effect("enable_trigger(yard#gate)");
    assert!(!s.f.world.has::<TriggerDisabled>(s.live("gate")));
    s.ticks(10);
    assert_eq!(s.fired(), [], "neither enter nor exit");
    // Inside again without an enter: leaving runs exit.
    s.walk(p, 1.0, 60);
    s.ticks(10);
    assert_eq!(s.fired(), [(PLAYER, 2)]);
    // Unloading its area with the player inside runs neither.
    s.walk(p, -1.0, 45);
    assert_eq!(s.fired(), [(PLAYER, 1)]);
    s.f.update(10_000.0);
    s.f.settle();
    assert!(
        !s.f.streaming
            .entities
            .contains_key(&placed_id("yard", "gate"))
    );
    s.ticks(30);
    assert_eq!(s.fired(), []);
}

// req: ENG-PHYS-021
#[test]
fn loading_a_save_made_inside_a_trigger_runs_no_enter() {
    let content = gate("");
    let mut s = Sim::new(&content);
    let p = s.player(-5.0);
    s.walk(p, 1.0, 75);
    assert_eq!(s.fired(), [(PLAYER, 1)]);
    let mut l = s.round_trip(&content);
    let p = l.f.streaming.player_entity().unwrap();
    assert!(l.f.world.get::<Transform>(p).unwrap().translation.x.abs() < 1.0);
    l.ticks(30);
    assert_eq!(l.fired(), [], "no enter after loading");
    l.walk(p, 1.0, 75);
    l.walk(p, -1.0, 75);
    assert_eq!(
        l.fired(),
        [(PLAYER, 2), (PLAYER, 1)],
        "leaving and re-entering"
    );
}

// req: ENG-PHYS-021
#[test]
fn an_entity_spawned_from_a_save_into_a_trigger_already_there_runs_no_enter() {
    let mut s = Sim::new(&gate(", condition = \"true\""));
    s.ticks(5);
    // Loading spawns the player as `install` does, into the trigger already in place.
    s.player(0.0);
    s.ticks(10);
    assert_eq!(s.fired(), []);
    // One that game code spawns there during play enters it.
    s.npc(0x10, 0.5, true);
    s.ticks(5);
    assert_eq!(s.fired(), [(0x10, 1)]);
}

// req: ENG-PHYS-073
#[test]
fn a_save_holds_a_disabled_trigger() {
    let content = gate("");
    let mut s = Sim::new(&content);
    s.player(-5.0);
    s.effect("disable_trigger(yard#gate)");
    let mut l = s.round_trip(&content);
    assert!(l.f.world.has::<TriggerDisabled>(l.live("gate")));
    let p = l.f.streaming.player_entity().unwrap();
    l.walk(p, 1.0, 150);
    l.ticks(30);
    assert!(l.f.world.get::<Transform>(p).unwrap().translation.x > 3.0);
    assert_eq!(l.fired(), [], "walking through runs nothing");
}

// req: ENG-PHYS-081
#[test]
fn a_trigger_evaluates_its_condition_only_when_an_overlap_starts() {
    let mut s = Sim::new(&gate(", condition = \"holds_key(other)\""));
    let p = s.player(-5.0);
    s.walk(p, 1.0, 75);
    assert_eq!(s.fired(), [], "entered without the item");
    s.f.world.insert(p, QuestKey {});
    s.ticks(30);
    assert_eq!(s.fired(), [], "given the item inside: no enter");
    s.walk(p, 1.0, 75);
    assert_eq!(s.fired(), [], "not counted, so no exit");
    s.walk(p, -1.0, 75);
    s.ticks(10);
    assert_eq!(s.fired(), [(PLAYER, 1)], "re-entering with the item");
}

// req: ENG-PHYS-082, ENG-PHYS-089
#[test]
fn an_npc_gaining_or_losing_its_capsule_inside_a_trigger_enters_or_leaves_it() {
    let mut s = Sim::new(&gate(", condition = \"true\""));
    s.player(-20.0);
    let n = s.npc(0x10, 0.0, false);
    s.ticks(10);
    assert_eq!(s.fired(), [], "nothing while reduced");
    s.f.world.insert(n, FullySimulated);
    s.tick();
    assert_eq!(
        s.fired(),
        [(0x10, 1)],
        "enter in the tick it enters full simulation"
    );
    for _ in 0..3 {
        s.f.world.remove::<FullySimulated>(n);
        s.ticks(5);
        s.f.world.insert(n, FullySimulated);
        s.ticks(5);
    }
    let logged: Vec<i64> = s.fired().into_iter().map(|(_, n)| n).collect();
    assert_eq!(logged, [2, 1, 2, 1, 2, 1]);
    s.f.world.insert(n, Inert {});
    s.ticks(5);
    assert_eq!(s.fired(), [(0x10, 2)], "marked inert inside: exit once");
}

// req: ENG-PHYS-084
#[test]
fn a_kinematic_door_swinging_through_a_trigger_runs_no_effects() {
    let mut s = Sim::new(&gate(", condition = \"true\""));
    let door = s.f.world.spawn();
    s.f.world.insert(door, Persistent(0x20));
    let shape = Shape::Box {
        half_extents: Vec3::new(0.05, 1.0, 0.5),
    };
    let body =
        s.f.world
            .resource_mut::<Physics>()
            .world
            .add_body(BodyDesc::new(
                BodyKind::Kinematic,
                Pose::at(Vec3::new(-4.0, 1.0, 0.0)),
                shape,
                Layer::WORLD,
                Owner::Entity(door.to_bits()),
            ))
            .unwrap();
    for i in 0..=120 {
        let x = -4.0 + 8.0 * i as f32 / 120.0;
        let yaw = mudwright_core::math::Quat::from_rotation_y(i as f32 * 0.05);
        s.f.world
            .resource_mut::<Physics>()
            .world
            .set_platform_target(
                body,
                Pose {
                    position: Vec3::new(x, 1.0, 0.0),
                    rotation: yaw,
                },
            );
        s.tick();
    }
    let at = s.f.world.resource::<Physics>().world.pose(body).unwrap();
    assert!(at.position.x > 3.0, "the door swung through: {at:?}");
    assert_eq!(s.fired(), []);
    // A character entering the same trigger is detected.
    let p = s.player(-5.0);
    s.walk(p, 1.0, 75);
    assert_eq!(s.fired(), [(PLAYER, 1)]);
}

#[test]
fn a_trigger_with_an_unknown_or_empty_shape_is_invalid_content() {
    let (logic, _) = logic();
    let world = {
        let mut w = World::new();
        crate::stream::register_components(&mut w);
        w.end_startup();
        w
    };
    for (extra, bad) in [
        ("shape = \"cone\", radius = 1", "shape"),
        ("shape = \"box\", size = [1, 0, 1]", "size"),
        ("shape = \"sphere\"", "radius"),
        ("shape = \"capsule\", radius = 1, height = 1", "height"),
        ("shape = \"asset\", radius = 1", "asset"),
    ] {
        let content = yard(&[format!(
            "{{ id = \"gate\", position = [0, 1, 0], components = {{ trigger = {{ {extra} }} }} }}"
        )]);
        let (v, _) = validate_content(&world, &content, &logic);
        assert_eq!(v.errors.len(), 1, "{extra}: {:?}", v.errors);
        assert!(
            v.errors[0].message.contains(&format!("`{bad}`")),
            "{extra}: {}",
            v.errors[0].message
        );
    }
    let (v, _) = validate_content(&world, &gate(""), &logic);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
}

#[test]
fn a_trigger_s_logic_compiles_with_its_place_entry_and_names_the_entering_entity() {
    let (logic, _) = logic();
    let world = {
        let mut w = World::new();
        crate::stream::register_components(&mut w);
        w.end_startup();
        w
    };
    let (v, _) = validate_content(&world, &gate(", condition = \"holds_key(other)\""), &logic);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let entry = v.get("place", "yard").unwrap();
    let l = EntityLogic::of_placed(entry, "gate").unwrap();
    assert_eq!(l.source, "yard#gate");
    assert!(l.condition("trigger.condition").is_some());
    assert_eq!(l.effects("trigger.enter").len(), 1);
    assert_eq!(l.effects("trigger.exit").len(), 1);
    // `other` is the trigger's alone: the area's own condition can't use it.
    let bad = place(
        "yard",
        0.0,
        "condition = \"holds_key(other)\"\n",
        "",
        "tex/shared",
    );
    let (v, _) = validate_content(&world, &bad, &logic);
    assert_eq!(v.errors.len(), 1, "{:?}", v.errors);
}
