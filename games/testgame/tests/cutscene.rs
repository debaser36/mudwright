//! The test game's cutscene state: ticks run, so an NPC keeps walking, while no player input
//! reaches a tick, a movement key held from before the cutscene began included; the cutscene
//! screen takes the input, and its skip button and back each return to Play. The frames run
//! as the main loop runs them, with a world holding the player and a walking NPC as a world
//! session would.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mudwright::{FrameSteps, Request, Runner, SettingTargets, Simulation, StateId, TickCx};
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate_stack,
};
use mudwright_core::math::{Vec2, Vec3};
use mudwright_ecs::{Entity, Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_physics::{
    BodyDesc, BodyKind, Layer as BodyLayer, Layers, Owner, PhysicsWorld, Pose, Shape,
};
use mudwright_platform::{
    ActionId, ActionRegistry, Bindings, ButtonState, DeviceEvent, InputMapper, Keycode, Scancode,
};
use mudwright_screens::{MenuActions, NavRepeat, ScreenInput, Settings, Views};
use mudwright_ui::Viewport;
use mudwright_world::{
    FullySimulated, MovementIntent, NoBounds, Npc, Persistent, Player, TickInput,
    register_components, register_physics, register_player_movement, register_world_kinds,
};
use testgame::{CUTSCENE, CUTSCENE_SCREEN, skip_button};

const FRAME: Duration = Duration::from_micros(16_667);
/// One second of frames.
const SECOND: usize = 60;
/// The NPC's walking speed in m/s, along +x.
const NPC_SPEED: f32 = 1.5;

/// The bindings the test game's data content sets.
fn content_bindings(registry: &ActionRegistry) -> Bindings {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(Arc::new(registry.clone())));
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let layer = Layer {
        mod_id: None,
        files: read_root(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/content"))).unwrap(),
    };
    let report = validate_stack(&[layer], &kinds, &LogicRegistry::new());
    assert!(report.content.errors.is_empty());
    collect_bindings(report.content.entries.values().map(|c| &c.entry), registry)
}

/// The on-foot actions a tick's input is watched for.
#[derive(Debug, Clone, Copy)]
struct Actions {
    movement: ActionId,
    jump: ActionId,
}

/// What one tick saw of them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    movement: Vec2,
    jump: ButtonState,
}

struct Steps<'a> {
    keys: &'a [DeviceEvent],
    menu: MenuActions,
    actions: Actions,
    simulation: &'a mut Simulation,
    world: &'a mut World,
    schedule: &'a mut Schedule,
    ticks: &'a mut Vec<Seen>,
}

impl FrameSteps for Steps<'_> {
    fn input(&mut self, mapper: &mut InputMapper) {
        for e in self.keys {
            mapper.handle(e);
        }
    }

    fn screens(&mut self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        for e in self.keys {
            input.device(e);
        }
        self.menu
            .route(&mut NavRepeat::default(), FRAME, mapper, input);
    }

    /// The game's simulation, then the world's tick phases with the tick's input, as a
    /// world session runs them.
    fn tick(&mut self, cx: &mut TickCx<'_>) {
        self.ticks.push(Seen {
            movement: cx.input.axis2(self.actions.movement),
            jump: cx.input.button(self.actions.jump),
        });
        (self.simulation)(cx);
        self.world.insert_resource(TickInput(cx.input.clone()));
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            self.schedule.run_phase(self.world, phase);
        }
    }
}

/// The test game in Play, frame by frame, with the player and an NPC walking along +x on a
/// floor whose top is at height 0.
struct Game {
    runner: Runner,
    settings: Settings<SettingTargets>,
    simulation: Simulation,
    world: World,
    schedule: Schedule,
    menu: MenuActions,
    actions: Actions,
    player: Entity,
    npc: Entity,
    ticks: Vec<Seen>,
}

impl Game {
    fn new() -> Self {
        let mut game = testgame::game();
        let registry = game.registry.clone();
        let mut runner = Runner::new(
            std::mem::take(&mut game.states),
            registry.clone(),
            game.tick,
        );
        runner
            .mapper
            .set_bindings(content_bindings(&registry))
            .unwrap();
        runner.set_screens(std::mem::take(&mut game.screens));
        let on_foot = registry.set("on_foot").unwrap();
        let actions = Actions {
            movement: registry.action(on_foot, "move").unwrap(),
            jump: registry.action(on_foot, "jump").unwrap(),
        };
        let tick = game.tick.tick().as_secs_f32();
        let mut physics = PhysicsWorld::new(Layers::new(), tick);
        let floor = Shape::Box {
            half_extents: Vec3::new(50.0, 0.1, 50.0),
        };
        let floor = BodyDesc::new(
            BodyKind::Static,
            Pose::at(Vec3::new(0.0, -0.1, 0.0)),
            floor,
            BodyLayer::WORLD,
            Owner::Terrain,
        );
        physics.add_body(floor).unwrap();
        let mut world = World::new();
        let mut b = ScheduleBuilder::new();
        register_components(&mut world);
        register_player_movement(&mut b, testgame::player_actions(&registry).unwrap());
        register_physics(&mut world, &mut b, physics);
        world.end_startup();
        let schedule = b.build(&mut world);
        let player = world.spawn();
        world.insert(player, Persistent(1));
        world.insert(player, Player);
        world.insert(
            player,
            Transform::from_translation(Vec3::new(0.0, 0.01, 0.0)),
        );
        // A fully simulated NPC walking along +x in every state that runs ticks, its intent
        // set as its routine's navigation would set it.
        let npc = world.spawn();
        world.insert(npc, Persistent(2));
        world.insert(npc, Npc);
        world.insert(npc, FullySimulated);
        world.insert(
            npc,
            Transform::from_translation(Vec3::new(-10.0, 0.01, 5.0)),
        );
        world.insert(
            npc,
            MovementIntent {
                velocity: Vec3::new(NPC_SPEED, 0.0, 0.0),
                ..MovementIntent::default()
            },
        );
        let mut g = Self {
            runner,
            settings: std::mem::take(&mut game.settings),
            simulation: std::mem::replace(&mut game.simulation, Box::new(|_| {})),
            world,
            schedule,
            menu: game.menu,
            actions,
            player,
            npc,
            ticks: Vec::new(),
        };
        for to in [StateId::MAIN_MENU, StateId::LOADING, StateId::PLAY] {
            let (r, _) = Request::to(to, "test");
            let r = if to == StateId::LOADING {
                r.with_payload(mudwright::LoadTarget::NewGame)
            } else {
                r
            };
            g.runner.request(r);
            g.frame(&[]);
        }
        g.frame(&[]);
        assert_eq!(g.state(), StateId::PLAY);
        g.ticks.clear();
        g
    }

    /// One frame: steps 0 to 3, and step 4.
    fn frame(&mut self, keys: &[DeviceEvent]) {
        let mut steps = Steps {
            keys,
            menu: self.menu,
            actions: self.actions,
            simulation: &mut self.simulation,
            world: &mut self.world,
            schedule: &mut self.schedule,
            ticks: &mut self.ticks,
        };
        self.runner.frame(FRAME, &mut steps);
        let views = Views::new(&self.settings).with_world(&self.world);
        self.runner.ui_update(Viewport::new(1920, 1080), views);
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(&[]);
        }
    }

    fn state(&self) -> StateId {
        self.runner.states.current()
    }

    fn cutscene(&self) -> StateId {
        self.runner.states.id(CUTSCENE).unwrap()
    }

    fn position(&self, e: Entity) -> Vec3 {
        self.world.get::<Transform>(e).unwrap().translation
    }

    /// Enters the cutscene from Play and runs its entry frame.
    fn enter_cutscene(&mut self) {
        self.runner.request(Request::to(self.cutscene(), "test").0);
        self.frame(&[]);
        assert_eq!(self.state(), self.cutscene());
    }
}

fn key(scancode: Scancode, c: char, down: bool) -> DeviceEvent {
    DeviceEvent::Key {
        scancode,
        keycode: Keycode::from_char(c),
        down,
        repeat: false,
    }
}

/// The horizontal distance between two points.
fn flat_distance(a: Vec3, b: Vec3) -> f32 {
    Vec2::new(a.x - b.x, a.z - b.z).length()
}

// req: ENG-ARCH-028
#[test]
fn in_the_cutscene_the_npc_walks_and_no_player_input_reaches_a_tick() {
    let mut g = Game::new();
    // W walks the player in Play, and stays held into the cutscene.
    g.frame(&[key(Scancode::W, 'w', true)]);
    let start = g.position(g.player);
    g.frames(SECOND / 2);
    assert!(flat_distance(g.position(g.player), start) > 0.5);
    assert!(g.ticks.iter().all(|t| t.movement.y > 0.0), "{:?}", g.ticks);

    g.enter_cutscene();
    // The capsule moves in the tick that sees the input, so the entry frame's tick may
    // still finish Play's last step.
    g.frame(&[]);
    g.ticks.clear();
    let player = g.position(g.player);
    let npc = g.position(g.npc);
    // One second with W held, then W pressed again and Space pressed, each a new edge.
    g.frames(SECOND);
    g.frame(&[key(Scancode::W, 'w', false), key(Scancode::W, 'w', true)]);
    g.frame(&[key(Scancode::SPACE, ' ', true)]);
    g.frame(&[key(Scancode::SPACE, ' ', false)]);
    g.frames(5);
    assert_eq!(g.state(), g.cutscene());
    assert!(g.ticks.len() >= SECOND, "{}", g.ticks.len());
    let none = Seen {
        movement: Vec2::ZERO,
        jump: ButtonState::default(),
    };
    assert!(g.ticks.iter().all(|t| *t == none), "{:?}", g.ticks);
    assert!(
        flat_distance(g.position(g.player), player) < 1.0e-3,
        "{:?} -> {:?}",
        player,
        g.position(g.player)
    );
    // The NPC keeps walking at its speed: 1.5 m/s over the cutscene's ticks so far.
    let walked = g.position(g.npc).x - npc.x;
    let expected = NPC_SPEED * g.ticks.len() as f32 / SECOND as f32;
    assert!(
        (walked - expected).abs() < 0.1 * expected,
        "walked {walked} m, expected {expected} m"
    );
}

// req: ENG-ARCH-028
#[test]
fn the_cutscene_screen_takes_the_input_and_skip_or_back_returns_to_play() {
    let mut g = Game::new();
    // Confirm on the skip button, then back.
    for (scancode, c) in [(Scancode::RETURN, '\r'), (Scancode::ESCAPE, '\u{1b}')] {
        g.enter_cutscene();
        // The cutscene screen holds input focus, on its skip button.
        assert_eq!(g.runner.ui.focused(CUTSCENE_SCREEN), Some(skip_button()));
        g.frames(10);
        assert_eq!(g.state(), g.cutscene());
        g.frame(&[key(scancode, c, true)]);
        g.frame(&[key(scancode, c, false)]);
        g.frames(3);
        assert_eq!(g.state(), StateId::PLAY, "{scancode:?}");
    }
}
