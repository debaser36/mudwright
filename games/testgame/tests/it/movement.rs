//! The test game's character on foot: its default bindings drive the engine's
//! player-movement system and character controller, from every connected device at once.

use std::sync::Arc;

use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate_stack,
};
use mudwright_core::math::{Vec2, Vec3};
use mudwright_ecs::{Entity, Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_physics::{
    BodyDesc, BodyKind, Layer as BodyLayer, Layers, Owner, PhysicsWorld, Pose, Shape,
};
use mudwright_platform::{
    ActionRegistry, Bindings, DeviceEvent, DeviceId, EnabledSets, GamepadAxis, InputMapper,
    Keycode, Scancode,
};
use mudwright_world::{
    CharacterMotion, MovementMode, Persistent, Player, TickInput, register_components,
    register_physics, register_player_movement,
};

const TICK: f32 = 1.0 / 60.0;

/// The bindings the test game's data content sets.
fn content_bindings(registry: &ActionRegistry) -> Bindings {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(Arc::new(registry.clone())));
    mudwright_world::register_world_kinds(&mut kinds, Arc::new(mudwright_world::NoBounds));
    let layer = Layer {
        mod_id: None,
        files: read_root(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/content"
        )))
        .unwrap(),
    };
    let report = validate_stack(&[layer], &kinds, &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    collect_bindings(report.content.entries.values().map(|c| &c.entry), registry)
}

/// The test game's character standing on a floor whose top is at height 0, with the
/// engine's player-movement system and physics.
fn character(registry: &ActionRegistry) -> (World, Schedule, Entity) {
    let mut physics = PhysicsWorld::new(Layers::new(), TICK);
    physics
        .add_body(BodyDesc::new(
            BodyKind::Static,
            Pose::at(Vec3::new(0.0, -0.1, 0.0)),
            Shape::Box {
                half_extents: Vec3::new(50.0, 0.1, 50.0),
            },
            BodyLayer::WORLD,
            Owner::Terrain,
        ))
        .unwrap();
    let mut world = World::new();
    let mut b = ScheduleBuilder::new();
    register_components(&mut world);
    register_player_movement(&mut b, testgame::player_actions(registry).unwrap());
    register_physics(&mut world, &mut b, physics);
    world.end_startup();
    let schedule = b.build(&mut world);
    let player = world.spawn();
    world.insert(player, Persistent(1));
    world.insert(
        player,
        Transform::from_translation(Vec3::new(0.0, 0.01, 0.0)),
    );
    world.insert(player, Player);
    (world, schedule, player)
}

/// How far half a second of ticks moves the character, with the mapper's input as it
/// stands after `events`.
fn half_a_second(
    mapper: &mut InputMapper,
    world: &mut World,
    schedule: &mut Schedule,
    player: Entity,
    events: &[DeviceEvent],
) -> Vec3 {
    for e in events {
        mapper.handle(e);
    }
    let start = world.get::<Transform>(player).unwrap().translation;
    for _ in 0..30 {
        mapper.route();
        world.insert_resource(TickInput(mapper.tick()));
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            schedule.run_phase(world, phase);
        }
    }
    let grounded = world
        .get::<CharacterMotion>(player)
        .is_some_and(|m| m.mode() == MovementMode::Grounded);
    assert!(grounded, "the character left the ground");
    world.get::<Transform>(player).unwrap().translation - start
}

fn w(down: bool) -> DeviceEvent {
    DeviceEvent::Key {
        scancode: Scancode::W,
        keycode: Keycode::from_char('w'),
        down,
        repeat: false,
    }
}

fn stick(pad: DeviceId, y: f32) -> DeviceEvent {
    DeviceEvent::GamepadAxis {
        pad,
        axis: GamepadAxis::LeftY,
        value: y,
    }
}

// req: ENG-PLAT-008
#[test]
fn w_then_either_of_two_pads_left_stick_moves_the_character_with_no_selection_step() {
    let game = testgame::game();
    let registry = game.registry.clone();
    let mut mapper = InputMapper::new(registry.clone());
    mapper.set_bindings(content_bindings(&registry)).unwrap();
    // Play's action sets, as the test game declares them.
    let on_foot = registry.set("on_foot").unwrap();
    mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![on_foot],
    });
    let (mut world, mut schedule, player) = character(&registry);
    let (one, two) = (DeviceId(1), DeviceId(2));
    // Two gamepads are connected, and nothing selects one.
    let connected = [
        DeviceEvent::GamepadConnected { pad: one },
        DeviceEvent::GamepadConnected { pad: two },
    ];
    let still = half_a_second(&mut mapper, &mut world, &mut schedule, player, &connected);
    assert!(still.length() < 1.0e-3, "{still}");
    // Forward is −z, the way the default camera looks; walking speed is 1.4 m/s.
    let forward = |moved: Vec3| moved.z < -0.5 && Vec2::new(moved.x, moved.y).length() < 0.05;
    for (press, release) in [
        (w(true), w(false)),
        (stick(one, 1.0), stick(one, 0.0)),
        (stick(two, 1.0), stick(two, 0.0)),
    ] {
        let moved = half_a_second(
            &mut mapper,
            &mut world,
            &mut schedule,
            player,
            std::slice::from_ref(&press),
        );
        assert!(forward(moved), "{press:?} moved the character by {moved}");
        // Released, the character stops within the half second, and then stands.
        half_a_second(&mut mapper, &mut world, &mut schedule, player, &[release]);
        let rest = half_a_second(&mut mapper, &mut world, &mut schedule, player, &[]);
        assert!(rest.length() < 1.0e-3, "{rest}");
    }
}
