use mudwright_platform::{
    ActionId, ActionSetId, Binding, Bindings, ButtonState, Keycode, Scancode, Slot, ValueType,
};
use mudwright_screens::{ScreenCx, ScreenDecl, Settings};
use mudwright_ui::Screen;

use super::*;
use mudwright_platform::DeviceEvent;

/// Frame steps from closures: device events, then screens, then ticks.
struct Steps<'a> {
    events: &'a [DeviceEvent],
    screens: &'a mut dyn FnMut(&mut InputMapper),
    tick: &'a mut dyn FnMut(&mut TickCx<'_>),
}

impl FrameSteps for Steps<'_> {
    fn input(&mut self, mapper: &mut InputMapper) {
        for e in self.events {
            mapper.handle(e);
        }
        (self.screens)(mapper);
    }
    fn tick(&mut self, cx: &mut TickCx<'_>) {
        (self.tick)(cx);
    }
}

fn run(
    runner: &mut Runner,
    time: Duration,
    events: &[DeviceEvent],
    screens: &mut dyn FnMut(&mut InputMapper),
    tick: &mut dyn FnMut(&mut TickCx<'_>),
) -> FrameReport {
    runner.frame(
        time,
        &mut Steps {
            events,
            screens,
            tick,
        },
    )
}
use crate::states::{LoadTarget, StateDecl, StateId};

const TICK: Duration = Duration::from_nanos(16_666_667);

struct Game {
    runner: Runner,
    jump: ActionId,
    menu_jump: ActionId,
    menu: ActionSetId,
    cutscene: StateId,
}

fn key(down: bool) -> DeviceEvent {
    DeviceEvent::Key {
        scancode: Scancode::SPACE,
        keycode: Keycode::from_char(' '),
        down,
        repeat: false,
    }
}

/// A game in Play, with jump on Space in the on-foot set that Play enables, and a menu set
/// that binds Space too, for screens.
fn game() -> Game {
    let mut registry = ActionRegistry::new();
    let on_foot = registry.add_set("on_foot");
    let menu = registry.add_set("menu");
    let jump = registry.add_action(on_foot, "jump", ValueType::Button, false);
    let menu_jump = registry.add_action(menu, "confirm", ValueType::Button, false);
    let mut bindings = Bindings::new(&registry);
    bindings.set(jump, Slot::Primary, Some(Binding::key(Scancode::SPACE)));
    bindings.set(
        menu_jump,
        Slot::Primary,
        Some(Binding::key(Scancode::SPACE)),
    );
    let mut states = States::new();
    states.set_action_sets(StateId::PLAY, vec![on_foot]);
    let mut cutscene = StateDecl::new("cutscene", true);
    cutscene.world_required = true;
    let cutscene = states.register(cutscene);
    states.allow("play", "cutscene");
    let mut runner = Runner::new(states, registry, TickSettings::default());
    runner.mapper.set_bindings(bindings).unwrap();
    let mut g = Game {
        runner,
        jump,
        menu_jump,
        menu,
        cutscene,
    };
    g.go(StateId::MAIN_MENU);
    let (r, _) = Request::to(StateId::LOADING, "test");
    g.runner.request(r.with_payload(LoadTarget::NewGame));
    g.frame(TICK, &[]);
    g.go(StateId::PLAY);
    assert_eq!(g.runner.states.current(), StateId::PLAY);
    g
}

impl Game {
    fn go(&mut self, to: StateId) -> FrameReport {
        self.runner.request(Request::to(to, "test").0);
        self.frame(TICK, &[])
    }

    /// One frame; returns its report and the jump state each tick saw.
    fn frame_seen(
        &mut self,
        time: Duration,
        events: &[DeviceEvent],
    ) -> (FrameReport, Vec<ButtonState>) {
        let jump = self.jump;
        let mut seen = Vec::new();
        let report = run(&mut self.runner, time, events, &mut |_| {}, &mut |cx| {
            seen.push(cx.input.button(jump));
        });
        (report, seen)
    }

    fn frame(&mut self, time: Duration, events: &[DeviceEvent]) -> FrameReport {
        self.frame_seen(time, events).0
    }
}

fn presses(seen: &[ButtonState]) -> u32 {
    seen.iter().map(|b| b.presses).sum()
}

// req: ENG-LOOP-007
#[test]
fn no_tick_runs_while_frozen() {
    let mut g = game();
    let before = g.runner.tick_count();
    g.runner.debug(DebugRequest::Freeze);
    for _ in 0..300 {
        g.frame(TICK, &[]);
    }
    // A pause and resume during the freeze.
    g.go(StateId::PAUSED);
    g.runner.request(Request::resume("test").0);
    for _ in 0..10 {
        g.frame(TICK, &[]);
    }
    assert_eq!(g.runner.states.current(), StateId::PLAY);
    assert_eq!(g.runner.tick_count(), before);
}

// req: ENG-LOOP-007
#[test]
fn a_play_test_started_while_frozen_runs_no_tick_until_a_step() {
    let mut states = States::new();
    states.set_action_sets(StateId::PLAY, Vec::new());
    let mut runner = Runner::new(states, ActionRegistry::new(), TickSettings::default());
    runner.request(Request::to(StateId::EDIT, "test").0);
    // Frozen in Edit first, then the play test starts.
    runner.debug(DebugRequest::Freeze);
    run(&mut runner, TICK, &[], &mut |_| {}, &mut |_| {});
    assert!(runner.frozen());
    runner.request(Request::to(StateId::PLAY, "editor").0);
    for _ in 0..20 {
        run(&mut runner, TICK, &[], &mut |_| {}, &mut |_| {});
    }
    assert!(runner.states.play_test());
    assert_eq!(runner.tick_count(), 0);
    runner.debug(DebugRequest::Step);
    let report = run(&mut runner, TICK, &[], &mut |_| {}, &mut |_| {});
    assert_eq!(report.ticks, 1);
}

// req: ENG-LOOP-017
#[test]
fn each_step_while_frozen_runs_exactly_one_tick() {
    let mut g = game();
    g.runner.debug(DebugRequest::Freeze);
    g.frame(TICK, &[]);
    let before = g.runner.tick_count();
    for _ in 0..10 {
        g.runner.debug(DebugRequest::Step);
        // Further steps in the same frame are ignored.
        g.runner.debug(DebugRequest::Step);
        let report = g.frame(TICK * 3, &[]);
        assert_eq!(report.ticks, 1);
        assert_eq!(report.factor, 1.0);
    }
    assert_eq!(g.runner.tick_count(), before + 10);
    // A freeze and a step requested in the same frame while not frozen.
    let mut g = game();
    g.runner.debug(DebugRequest::Freeze);
    g.runner.debug(DebugRequest::Step);
    assert_eq!(g.frame(TICK * 2, &[]).ticks, 1);
}

// req: ENG-LOOP-031
#[test]
fn edge_events_made_while_frozen_wait_for_the_next_tick() {
    let mut g = game();
    g.runner.debug(DebugRequest::Freeze);
    g.frame(TICK, &[]);
    g.frame(TICK, &[key(true), key(false)]);
    g.frame(TICK, &[]);
    g.runner.debug(DebugRequest::Step);
    let (_, seen) = g.frame_seen(TICK, &[]);
    assert_eq!(presses(&seen), 1);
    // Without a step: the first tick after the freeze ends.
    g.frame(TICK, &[key(true), key(false)]);
    g.runner.debug(DebugRequest::Unfreeze);
    let (report, seen) = g.frame_seen(TICK, &[]);
    assert!(report.entry_frame && seen.is_empty());
    let mut total = 0;
    for _ in 0..5 {
        total += presses(&g.frame_seen(TICK, &[]).1);
    }
    assert_eq!(total, 1);
}

// req: ENG-LOOP-054
#[test]
fn a_step_in_an_entry_frame_or_outside_a_freeze_runs_no_tick() {
    let mut g = game();
    g.runner.debug(DebugRequest::Freeze);
    g.frame(TICK, &[]);
    g.runner.debug(DebugRequest::Step);
    g.runner.debug(DebugRequest::Unfreeze);
    assert_eq!(g.frame(TICK, &[]).ticks, 0);
    // In Play, not frozen: no extra tick beyond what the accumulator gives.
    let mut g = game();
    g.frame(TICK, &[]);
    g.runner.debug(DebugRequest::Step);
    assert_eq!(g.frame(Duration::from_millis(1), &[]).ticks, 0);
    // In Paused, frozen.
    g.go(StateId::PAUSED);
    g.runner.debug(DebugRequest::Freeze);
    g.frame(TICK, &[]);
    g.runner.debug(DebugRequest::Step);
    assert_eq!(g.frame(TICK, &[]).ticks, 0);
}

// req: ENG-ARCH-018
#[test]
fn every_edge_reaches_exactly_one_tick_or_the_ui() {
    let mut g = game();
    g.frame(TICK, &[]);
    // Presses in frames that run 0, 1, and 4 ticks.
    let mut total = 0;
    for time in [Duration::from_millis(1), TICK, TICK * 4, TICK, TICK] {
        let (_, seen) = g.frame_seen(time, &[key(true), key(false)]);
        total += presses(&seen);
    }
    // Each of the five presses reaches exactly one tick: none dropped or duplicated.
    assert_eq!(total, 5);
    // A press consumed by an open screen reaches no tick.
    let (menu, confirm) = (g.menu, g.menu_jump);
    let mut screens = Screens::new();
    let overlay = ScreenDecl::overlay().sets(vec![menu]);
    screens.register(
        "menu",
        overlay,
        |_: &mut ScreenCx<'_>, _: &mut Screen<'_>| {},
    );
    g.runner.set_screens(screens);
    g.runner.screens.open("menu");
    g.runner
        .ui_update(Viewport::new(1920, 1080), &Settings::<()>::new());
    let jump = g.jump;
    let mut seen = Vec::new();
    run(
        &mut g.runner,
        TICK,
        &[key(true), key(false)],
        &mut |m| {
            assert_eq!(m.read(confirm).presses, 1);
            m.consume(confirm);
        },
        &mut |cx| seen.push(cx.input.button(jump)),
    );
    assert_eq!(presses(&seen), 0);
    g.runner.screens.close("menu");
    g.runner
        .ui_update(Viewport::new(1920, 1080), &Settings::<()>::new());
    // A press queued in a frame without a tick, then a pause: no tick after resuming.
    g.frame(Duration::from_millis(1), &[key(true), key(false)]);
    g.go(StateId::PAUSED);
    g.runner.request(Request::resume("test").0);
    let mut total = 0;
    for _ in 0..5 {
        total += presses(&g.frame_seen(TICK, &[]).1);
    }
    assert_eq!(total, 0);
    // Pressed and released while paused: no tick sees it. Pressed and held: seen as held.
    g.go(StateId::PAUSED);
    g.frame(TICK, &[key(true), key(false)]);
    g.frame(TICK, &[key(true)]);
    g.runner.request(Request::resume("test").0);
    g.frame(TICK, &[]);
    let (_, seen) = g.frame_seen(TICK, &[]);
    assert_eq!(seen.len(), 1);
    assert!(seen[0].down && seen[0].presses == 0, "{:?}", seen[0]);
}

// req: ENG-ARCH-029
#[test]
fn every_tick_of_a_frame_sees_the_held_state_read_at_its_start() {
    let mut g = game();
    g.frame(TICK, &[key(true)]);
    let (_, seen) = g.frame_seen(TICK * 4, &[]);
    assert_eq!(seen.len(), 4);
    assert!(seen.iter().all(|b| b.down));
    // Released during that frame: the release arrives with the next frame's events.
    let (_, seen) = g.frame_seen(TICK, &[key(false)]);
    assert!(!seen[0].down && seen[0].releases == 1);
}

// req: ENG-ARCH-030
#[test]
fn a_transition_during_a_tick_takes_effect_right_after_it() {
    let mut g = game();
    g.frame(TICK, &[]);
    let cutscene = g.cutscene;
    let mut calls = 0;
    let report = run(&mut g.runner, TICK * 4, &[], &mut |_| {}, &mut |cx| {
        calls += 1;
        if calls == 1 {
            cx.requests.push(Request::to(cutscene, "tick").0);
        }
    });
    assert_eq!(report.ticks, 1);
    assert_eq!(g.runner.states.current(), cutscene);
    assert!(report.entry_frame);
    // The cutscene's first tick runs in a later frame, as the accumulator gives it: the
    // entry frame left less than a tick, so one tick's frame time runs exactly one.
    assert!(g.runner.accumulator().accumulated_ns() < TICK.as_nanos() as u64);
    assert_eq!(g.frame(TICK, &[]).ticks, 1);
}

// req: ENG-CORE-041
#[test]
fn a_job_result_reaches_the_world_only_in_the_next_frames_step_2() {
    use mudwright_core::{JobClass, WorkerPool};

    /// Steps that submit a job in the first tick and apply results in step 2, recording
    /// in which step each change to the world happened.
    struct JobSteps {
        pool: WorkerPool<Vec<&'static str>>,
        world: Vec<&'static str>,
        steps: Vec<(&'static str, usize)>,
        submitted: bool,
    }
    impl FrameSteps for JobSteps {
        fn input(&mut self, _: &mut InputMapper) {
            self.steps.push(("step 1", self.world.len()));
        }
        fn results(&mut self) {
            self.pool.apply_results(&mut self.world, || true);
            self.steps.push(("step 2", self.world.len()));
        }
        fn tick(&mut self, _: &mut TickCx<'_>) {
            if !self.submitted {
                self.submitted = true;
                self.pool.submit(
                    JobClass::Background,
                    || (),
                    |(), world| world.push("result"),
                );
                // The job finishes during step 3.
                self.pool.wait_for_results(1);
            }
            self.steps.push(("step 3", self.world.len()));
        }
    }
    let mut g = game();
    let mut steps = JobSteps {
        pool: WorkerPool::with_logical_cores(4),
        world: Vec::new(),
        steps: Vec::new(),
        submitted: false,
    };
    g.runner.frame(TICK, &mut steps);
    g.runner.frame(TICK, &mut steps);
    // The world is unchanged until the next frame's step 2.
    assert_eq!(
        steps.steps,
        [
            ("step 1", 0),
            ("step 2", 0),
            ("step 3", 0),
            ("step 1", 0),
            ("step 2", 1),
            ("step 3", 1)
        ]
    );
}

/// Runs one frame with no input, counting ticks and recording each tick's length.
fn ticks_of(runner: &mut Runner, time: Duration, lengths: &mut Vec<Duration>) -> u32 {
    run(runner, time, &[], &mut |_| {}, &mut |cx| {
        lengths.push(cx.tick_length)
    })
    .ticks
}

fn in_play(rate: u32) -> Runner {
    let mut runner = Runner::new(
        States::new(),
        ActionRegistry::new(),
        TickSettings::new(rate, 4, Duration::from_micros(200)),
    );
    let mut none = Vec::new();
    for to in [StateId::MAIN_MENU, StateId::LOADING, StateId::PLAY] {
        let (r, _) = Request::to(to, "test");
        let r = if to == StateId::LOADING {
            r.with_payload(LoadTarget::NewGame)
        } else {
            r
        };
        runner.request(r);
        ticks_of(&mut runner, TICK, &mut none);
    }
    assert_eq!(runner.states.current(), StateId::PLAY);
    runner
}

// req: ENG-LOOP-001
#[test]
fn every_tick_has_the_length_of_the_registered_rate() {
    for (rate, length) in [(30, 33_333_333), (60, 16_666_667)] {
        for fps in [30_u64, 60, 144] {
            let mut runner = in_play(rate);
            let mut lengths = Vec::new();
            let mut seed = 0x1234_u64;
            for i in 0..600 {
                // The cap's frame time, with up to ±0.5 ms of jitter on every other frame.
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let jitter = if i % 2 == 0 {
                    (seed % 1_000_001) as i64 - 500_000
                } else {
                    0
                };
                let frame = (1_000_000_000 / fps) as i64 + jitter;
                ticks_of(
                    &mut runner,
                    Duration::from_nanos(frame as u64),
                    &mut lengths,
                );
            }
            assert!(
                lengths.len() > 100,
                "rate {rate} at {fps} fps ran {} ticks",
                lengths.len()
            );
            assert!(
                lengths.iter().all(|l| *l == Duration::from_nanos(length)),
                "rate {rate} at {fps} fps"
            );
        }
    }
}

// req: ENG-LOOP-018
#[test]
fn an_entry_frame_runs_no_tick_and_the_next_runs_one() {
    let mut lengths = Vec::new();
    // The frame entering Play from Loading measured 8 s.
    let mut runner = in_play(60);
    runner.request(Request::to(StateId::PAUSED, "test").0);
    ticks_of(&mut runner, TICK, &mut lengths);
    runner.request(Request::resume("test").0);
    let report = run(
        &mut runner,
        Duration::from_secs(8),
        &[],
        &mut |_| {},
        &mut |_| {},
    );
    assert!(report.entry_frame);
    assert_eq!(report.ticks, 0);
    assert_eq!(
        ticks_of(&mut runner, Duration::from_micros(16_700), &mut lengths),
        1
    );

    // The frame that ends a 5 s freeze, with and without a step just before.
    for step_first in [false, true] {
        let mut runner = in_play(60);
        runner.debug(DebugRequest::Freeze);
        for _ in 0..300 {
            ticks_of(&mut runner, TICK, &mut lengths);
        }
        if step_first {
            runner.debug(DebugRequest::Step);
            assert_eq!(ticks_of(&mut runner, TICK, &mut lengths), 1);
        }
        runner.debug(DebugRequest::Unfreeze);
        assert_eq!(
            ticks_of(&mut runner, Duration::from_secs(8), &mut lengths),
            0
        );
        assert_eq!(
            ticks_of(&mut runner, Duration::from_micros(16_700), &mut lengths),
            1,
            "step first: {step_first}"
        );
    }

    // An on-enter hook stalled for 8 s: the entry frame reads the clock again afterward, so
    // the next frames measure only their own time, at the 60 fps cap.
    let mut runner = in_play(60);
    runner.request(Request::to(StateId::PAUSED, "test").0);
    ticks_of(&mut runner, TICK, &mut lengths);
    runner.request(Request::resume("test").0);
    assert_eq!(
        ticks_of(&mut runner, Duration::from_secs(8), &mut lengths),
        0
    );
    let mut per_frame = Vec::new();
    for _ in 0..10 {
        per_frame.push(ticks_of(&mut runner, TICK, &mut lengths));
    }
    assert!(per_frame.iter().all(|&n| n <= 1), "{per_frame:?}");
    assert!(per_frame[..3].iter().sum::<u32>() >= 1, "{per_frame:?}");
}

// req: ENG-ARCH-028
#[test]
fn a_registered_state_without_action_sets_gets_no_player_input() {
    let mut g = game();
    let cutscene = g.cutscene;
    // A movement key held from before the cutscene began.
    g.frame(TICK, &[key(true)]);
    g.runner.request(Request::to(cutscene, "test").0);
    g.frame(TICK, &[]);
    assert_eq!(g.runner.states.current(), cutscene);
    for _ in 0..10 {
        let (_, seen) = g.frame_seen(TICK, &[key(false), key(true)]);
        assert!(
            seen.iter().all(|b| *b == ButtonState::default()),
            "{seen:?}"
        );
    }
}
