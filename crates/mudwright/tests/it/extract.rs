//! Render-extract driven by the frame driver: drawn positions between ticks (ENG-ARCH-021)
//! and the interpolation factor across states that run no ticks (ENG-LOOP-055).

use std::time::Duration;

use mudwright::{
    FrameReport, FrameSteps, LoadTarget, Request, Runner, StateId, States, TickCx, TickSettings,
};
use mudwright_core::math::Vec3;
use mudwright_ecs::{
    Entity, Phase, Schedule, ScheduleBuilder, Transform, World, add_transform_propagation,
};
use mudwright_platform::{ActionRegistry, InputMapper};
use mudwright_render::{MeshInfo, Scene, Sphere};
use mudwright_world::{Extracted, Model, add_extract_systems, register_extract};

/// The injected frame time.
const FRAME: Duration = Duration::from_nanos(6_944_444);
/// The test entity's speed in m/s.
const SPEED: f32 = 5.0;

/// A world whose ticks move one entity along x at [`SPEED`].
struct Game {
    w: World,
    s: Schedule,
    mover: Option<Entity>,
}

impl FrameSteps for Game {
    fn input(&mut self, _: &mut InputMapper) {}

    fn tick(&mut self, cx: &mut TickCx<'_>) {
        self.w.copy_previous_transforms();
        self.s.run_phase(&mut self.w, Phase::PreTick);
        if let Some(e) = self.mover {
            let mut t = self.w.get_mut::<Transform>(e).unwrap();
            t.translation.x += SPEED * cx.tick_length.as_secs_f32();
        }
        self.s.run_phase(&mut self.w, Phase::Tick);
        self.s.run_phase(&mut self.w, Phase::PostTick);
    }
}

impl Game {
    fn new() -> Self {
        let mut w = World::new();
        register_extract(&mut w);
        w.end_startup();
        let mut b = ScheduleBuilder::new();
        add_transform_propagation(&mut b);
        add_extract_systems(&mut b);
        let s = b.build(&mut w);
        Self { w, s, mover: None }
    }

    /// Loads a new world: one entity with a model at the origin.
    fn new_world(&mut self) {
        self.w.replace();
        let mesh = self.w.resource_mut::<Scene>().add_mesh(MeshInfo {
            bounds: Sphere {
                center: Vec3::ZERO,
                radius: 1.0,
            },
            levels: 1,
            parts: 1,
            uv_density: 1.0,
        });
        let e = self.w.spawn();
        self.w.insert(e, Transform::IDENTITY);
        self.w.insert(e, Model::new(mesh));
        self.mover = Some(e);
    }

    /// One frame: steps 0 to 3, then render-extract with the frame's factor.
    fn frame(&mut self, runner: &mut Runner) -> FrameReport {
        let report = runner.frame(FRAME, self);
        self.w.resource_mut::<Scene>().interpolation = report.factor;
        self.s.run_phase(&mut self.w, Phase::RenderExtract);
        report
    }

    fn drawn_x(&self) -> f32 {
        let e = self.mover.unwrap();
        let h = self.w.resource::<Extracted>().instance(e).unwrap();
        self.w
            .resource::<Scene>()
            .instance(h)
            .unwrap()
            .transform
            .translation
            .x
    }

    fn go(&mut self, runner: &mut Runner, request: Request) -> FrameReport {
        runner.request(request);
        self.frame(runner)
    }
}

/// A game in Play with a fresh world.
fn in_play() -> (Runner, Game) {
    let mut runner = Runner::new(
        States::new(),
        ActionRegistry::new(),
        TickSettings::default(),
    );
    let mut game = Game::new();
    game.go(&mut runner, Request::to(StateId::MAIN_MENU, "test").0);
    start_new_game(&mut runner, &mut game);
    (runner, game)
}

fn start_new_game(runner: &mut Runner, game: &mut Game) -> FrameReport {
    let (r, _) = Request::to(StateId::LOADING, "test");
    game.go(runner, r.with_payload(LoadTarget::NewGame));
    game.new_world();
    let report = game.go(runner, Request::to(StateId::PLAY, "test").0);
    assert_eq!(runner.states.current(), StateId::PLAY);
    report
}

// req: ENG-ARCH-021
#[test]
fn a_constant_speed_moves_the_same_distance_every_frame() {
    let (mut runner, mut game) = in_play();
    // Let the motion start: the first ticks move from rest.
    for _ in 0..20 {
        game.frame(&mut runner);
    }
    let expected = SPEED * FRAME.as_secs_f32();
    let mut last = game.drawn_x();
    let mut ticks = 0;
    for frame in 0..300 {
        ticks += game.frame(&mut runner).ticks;
        let x = game.drawn_x();
        let moved = x - last;
        assert!(
            (moved - expected).abs() <= expected * 0.01,
            "frame {frame} moved {moved} m, not {expected} m"
        );
        last = x;
    }
    assert!(ticks > 100, "the frames ran ticks");
}

// req: ENG-LOOP-055
#[test]
fn pausing_keeps_the_drawn_position_and_a_new_game_starts_at_factor_0() {
    let (mut runner, mut game) = in_play();
    for _ in 0..10 {
        game.frame(&mut runner);
    }
    let report = game.go(&mut runner, Request::to(StateId::PAUSED, "test").0);
    assert_eq!(runner.states.current(), StateId::PAUSED);
    let paused_at = game.drawn_x();
    let factor = report.factor;
    for _ in 0..60 {
        let report = game.frame(&mut runner);
        assert_eq!(report.ticks, 0);
        assert_eq!(report.factor, factor);
        assert_eq!(game.drawn_x(), paused_at);
    }
    game.go(&mut runner, Request::resume("test").0);
    assert_eq!(runner.states.current(), StateId::PLAY);
    let mut last = paused_at;
    for frame in 0..60 {
        game.frame(&mut runner);
        let x = game.drawn_x();
        assert!(
            x >= last,
            "frame {frame} after resuming drew {x}, behind {last}"
        );
        last = x;
    }
    assert!(last > paused_at, "the entity moves again");

    // Quit to the main menu and start a new game.
    game.go(&mut runner, Request::to(StateId::PAUSED, "test").0);
    game.go(&mut runner, Request::to(StateId::MAIN_MENU, "test").0);
    let report = start_new_game(&mut runner, &mut game);
    assert!(report.entry_frame);
    assert_eq!(report.factor, 0.0);
    assert_eq!(game.drawn_x(), 0.0);
}
