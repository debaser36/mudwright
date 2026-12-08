//! The screen stack driven by the frame driver: input masked below a modal screen
//! (ENG-UI-012), pausing screens (ENG-UI-013), the frames from which an opened screen masks
//! and takes input (ENG-UI-014), screens kept through Play, Paused, and Hold (ENG-UI-044), and
//! mouse capture (ENG-UI-046).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use mudwright::{
    FrameReport, FrameSteps, LoadTarget, Request, RequestKind, Runner, StateId, States, Target,
    TickCx, TickSettings,
};
use mudwright_core::math::Vec2;
use mudwright_platform::{
    ActionId, ActionRegistry, Binding, Bindings, DeviceEvent, DeviceId, Input, InputMapper,
    Keycode, Scancode, Slot, ValueType,
};
use mudwright_screens::{ScreenCx, ScreenDecl, ScreenInput, Screens, Settings};
use mudwright_ui::{Decl, Key, Screen, Viewport};

const TICK: Duration = Duration::from_nanos(16_666_667);
/// The player's walking speed, in m/s.
const SPEED: f32 = 4.0;

/// What the ticks saw of the player's input.
#[derive(Debug, Default)]
struct Player {
    /// The distance walked, in m.
    walked: f32,
    /// Forward presses seen.
    presses: u32,
    /// Whether forward was down, per tick.
    down: Vec<bool>,
    /// The mouse-look delta seen.
    look: Vec2,
}

struct Steps<'a> {
    events: &'a [DeviceEvent],
    actions: Actions,
    player: &'a mut Player,
}

#[derive(Debug, Clone, Copy)]
struct Actions {
    forward: ActionId,
    look: ActionId,
    confirm: ActionId,
}

impl FrameSteps for Steps<'_> {
    fn input(&mut self, mapper: &mut InputMapper) {
        for e in self.events {
            mapper.handle(e);
        }
    }

    fn screens(&mut self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        if mapper.read(self.actions.confirm).presses > 0 {
            input.confirm();
            mapper.consume(self.actions.confirm);
        }
    }

    fn tick(&mut self, cx: &mut TickCx<'_>) {
        let forward = cx.input.button(self.actions.forward);
        if forward.down {
            self.player.walked += SPEED * cx.tick_length.as_secs_f32();
        }
        self.player.presses += forward.presses;
        self.player.down.push(forward.down);
        self.player.look += cx.input.delta2(self.actions.look);
    }
}

type Log = Rc<RefCell<Vec<(u64, String)>>>;

/// A game in Play: forward on W and mouse look in the on-foot set that Play enables, confirm
/// on Enter in a menu set that the screens enable, a HUD overlay as Play's screen, and modal
/// screens that log their buttons' activations with the frame number.
struct Game {
    runner: Runner,
    actions: Actions,
    player: Player,
    frame: Rc<Cell<u64>>,
    log: Log,
}

/// A modal screen of two buttons, its second named as its default focus.
fn buttons(
    name: &'static str,
    frame: &Rc<Cell<u64>>,
    log: &Log,
) -> impl FnMut(&mut ScreenCx<'_>, &mut Screen<'_>) + 'static {
    let (frame, log) = (frame.clone(), log.clone());
    move |_, s| {
        s.panel(Decl::new().at(760.0, 480.0).row().gap(100.0), |s| {
            for (button, default) in [("cancel", false), ("ok", true)] {
                let mut d = Decl::new().key(Key::Name(button)).size(150.0, 60.0);
                if default {
                    d = d.default_focus();
                }
                if s.button(d).activated {
                    log.borrow_mut()
                        .push((frame.get(), format!("{name} {button}")));
                }
            }
        });
    }
}

impl Game {
    /// With the inventory pausing or not.
    fn new(pausing_inventory: bool) -> Self {
        let mut registry = ActionRegistry::new();
        let on_foot = registry.add_set("on_foot");
        let menu = registry.add_set("menu");
        let actions = Actions {
            forward: registry.add_action(on_foot, "forward", ValueType::Button, false),
            look: registry.add_action(on_foot, "look", ValueType::Delta2, false),
            confirm: registry.add_action(menu, "confirm", ValueType::Button, false),
        };
        let mut bindings = Bindings::new(&registry);
        let key = |k| Some(Binding::key(k));
        bindings.set(actions.forward, Slot::Primary, key(Scancode::W));
        bindings.set(actions.confirm, Slot::Primary, key(Scancode::RETURN));
        let motion = Some(Binding::input(Input::MouseMotion));
        bindings.set(actions.look, Slot::Primary, motion);
        let mut states = States::new();
        states.set_action_sets(StateId::PLAY, vec![on_foot]);
        states.set_screens(StateId::PLAY, &["hud"]);
        let mut runner = Runner::new(states, registry, TickSettings::default());
        runner.mapper.set_bindings(bindings).unwrap();

        let (frame, log) = (Rc::new(Cell::new(0)), Log::default());
        let mut screens = Screens::new();
        let nothing = |_: &mut ScreenCx<'_>, _: &mut Screen<'_>| {};
        screens.register("hud", ScreenDecl::overlay(), nothing);
        let modal = || ScreenDecl::modal().sets(vec![menu]);
        let inventory = if pausing_inventory {
            modal().pausing()
        } else {
            modal()
        };
        screens.register("inventory", inventory, buttons("inventory", &frame, &log));
        screens.register("journal", modal().pausing(), nothing);
        screens.register("dialog", modal(), buttons("dialog", &frame, &log));
        screens.register("dialogue", modal(), buttons("dialogue", &frame, &log));
        runner.set_screens(screens);

        let mut g = Self {
            runner,
            actions,
            player: Player::default(),
            frame,
            log,
        };
        g.go(StateId::MAIN_MENU);
        let (r, _) = Request::to(StateId::LOADING, "test");
        g.runner.request(r.with_payload(LoadTarget::NewGame));
        g.frame(&[]);
        g.go(StateId::PLAY);
        assert_eq!(g.state(), StateId::PLAY);
        g
    }

    fn state(&self) -> StateId {
        self.runner.states.current()
    }

    fn go(&mut self, to: StateId) -> FrameReport {
        self.runner.request(Request::to(to, "test").0);
        self.frame(&[])
    }

    /// One frame: steps 0 to 3, then `in_step4` and step 4.
    fn frame_with(
        &mut self,
        events: &[DeviceEvent],
        in_step4: impl FnOnce(&mut Runner),
    ) -> FrameReport {
        self.frame.set(self.frame.get() + 1);
        let mut steps = Steps {
            events,
            actions: self.actions,
            player: &mut self.player,
        };
        let report = self.runner.frame(TICK, &mut steps);
        in_step4(&mut self.runner);
        self.runner
            .ui_update(Viewport::new(1920, 1080), &Settings::<()>::new());
        report
    }

    fn frame(&mut self, events: &[DeviceEvent]) -> FrameReport {
        self.frame_with(events, |_| {})
    }

    fn open(&mut self, screen: &str) -> FrameReport {
        self.frame_with(&[], |r| r.screens.open(screen))
    }

    fn close(&mut self, screen: &str) -> FrameReport {
        self.frame_with(&[], |r| r.screens.close(screen))
    }

    fn open_screens(&self) -> Vec<String> {
        self.runner.screens.names().map(str::to_owned).collect()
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

fn w(down: bool) -> DeviceEvent {
    key(Scancode::W, 'w', down)
}

fn enter(down: bool) -> [DeviceEvent; 1] {
    [key(Scancode::RETURN, '\r', down)]
}

fn mouse(dx: f32) -> [DeviceEvent; 1] {
    [DeviceEvent::MouseMotion {
        mouse: DeviceId(1),
        delta: Vec2::new(dx, 0.0),
    }]
}

// req: ENG-UI-012
#[test]
fn a_modal_screen_masks_held_movement_until_it_closes_without_a_press_edge() {
    let mut g = Game::new(false);
    g.open("inventory");
    g.frame(&[w(true)]);
    // Two seconds of holding forward.
    for _ in 0..120 {
        g.frame(&[]);
    }
    assert!(g.player.down.len() >= 120);
    assert_eq!(g.player.walked, 0.0);

    g.close("inventory");
    for _ in 0..60 {
        g.frame(&[]);
    }
    assert!(g.player.walked > 0.9 * SPEED, "{}", g.player.walked);
    assert_eq!(g.player.presses, 0);
}

// req: ENG-UI-013
#[test]
fn pausing_screens_pause_from_the_next_frame_until_the_last_one_closes() {
    let mut g = Game::new(true);
    g.open("inventory");
    assert_eq!(g.state(), StateId::PLAY);
    let report = g.frame(&[]);
    assert_eq!(report.applied.first().map(|a| a.to), Some(StateId::PAUSED));
    assert_eq!(g.state(), StateId::PAUSED);

    g.open("journal");
    g.frame(&[]);
    g.close("journal");
    for _ in 0..3 {
        g.frame(&[]);
        assert_eq!(g.state(), StateId::PAUSED);
    }

    g.close("inventory");
    assert_eq!(g.state(), StateId::PAUSED);
    let report = g.frame(&[]);
    assert_eq!(report.applied.first().map(|a| a.to), Some(StateId::PLAY));
    assert_eq!(g.state(), StateId::PLAY);
}

// req: ENG-UI-014
#[test]
fn an_opened_screen_masks_input_from_the_next_frame_and_takes_it_from_the_one_after() {
    // A confirm edge in frame N, when the dialog is requested, in N + 1, and in N + 2.
    for confirm_in in 0..3 {
        let mut g = Game::new(false);
        let ticks_before = g.player.down.len();
        let mut events = vec![w(true)];
        let mut first = 0;
        for k in 0..6 {
            if k == confirm_in {
                events.extend(enter(true));
            }
            let request = k == 0;
            let report = g.frame_with(&events, |r| {
                if request {
                    r.screens.open("dialog");
                }
            });
            if k == 0 {
                first = g.frame.get();
                // Frame N's ticks still see the held key.
                assert!(report.ticks > 0);
                assert!(g.player.down[ticks_before..].iter().all(|&d| d));
            }
            events.clear();
            if k == confirm_in {
                events.extend(enter(false));
            }
        }
        // From frame N + 1 on, no tick sees the movement key.
        let ticks = &g.player.down[ticks_before..];
        assert!(ticks.len() >= 6);
        assert!(ticks[1..].iter().all(|&d| !d), "{ticks:?}");

        let log = g.log.borrow();
        if confirm_in < 2 {
            assert!(log.is_empty(), "confirm in N + {confirm_in}: {log:?}");
        } else {
            assert_eq!(*log, [(first + 2, "dialog ok".to_owned())]);
        }
    }
}

// req: ENG-UI-044
#[test]
fn an_opened_screen_stays_through_play_paused_and_hold_and_closes_with_the_main_menu() {
    let mut g = Game::new(false);
    g.open("dialogue");
    assert_eq!(g.open_screens(), ["hud", "dialogue"]);

    // A teleport into an unloaded area: Hold, then back to Play once it is loaded.
    let (hold, _) = Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "teleport");
    g.runner.request(hold);
    g.frame(&[]);
    assert_eq!(g.state(), StateId::HOLD);
    assert_eq!(g.open_screens(), ["dialogue"]);
    g.go(StateId::PAUSED);
    g.runner.request(Request::resume("test").0);
    g.frame(&[]);
    assert_eq!(g.state(), StateId::HOLD);
    g.runner.end_hold();
    g.frame(&[]);
    assert_eq!(g.state(), StateId::PLAY);
    assert_eq!(g.open_screens(), ["hud", "dialogue"]);

    // The conversation goes on: its default button still answers.
    g.frame(&enter(true));
    g.frame(&enter(false));
    assert_eq!(g.log.borrow().last().unwrap().1, "dialogue ok");

    g.go(StateId::PAUSED);
    assert!(g.runner.screens.is_open("dialogue"));
    g.go(StateId::MAIN_MENU);
    assert!(g.open_screens().is_empty());
}

// req: ENG-UI-046
#[test]
fn a_modal_screen_frees_the_mouse_during_mouse_look_and_closing_it_captures_again() {
    let mut g = Game::new(false);
    g.runner.mapper.set_captured(true);
    g.frame(&mouse(10.0));
    assert!(g.player.look.x > 0.0);

    g.open("inventory");
    assert_eq!(g.runner.take_capture_change(), Some(false));
    assert!(!g.runner.mapper.captured());
    g.player.look = Vec2::ZERO;
    for _ in 0..5 {
        g.frame(&mouse(10.0));
    }
    assert_eq!(g.player.look, Vec2::ZERO);

    g.close("inventory");
    assert_eq!(g.runner.take_capture_change(), Some(true));
    assert!(g.runner.mapper.captured());
    g.frame(&mouse(10.0));
    assert!(g.player.look.x > 0.0);
    assert_eq!(g.runner.take_capture_change(), None);
}
