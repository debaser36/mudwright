//! The frame driver: steps 0, 1, 3, and 4 of the frame sequence, with the two application
//! points, input routing to the screens and to ticks, the screen stack, and freeze and step
//! (ENG-LOOP, Frame sequence; Tick debugging; ENG-ARCH, Input routing; ENG-UI, Screens and
//! focus). It takes its frame times and device events from the caller, so the main loop
//! feeds it from the platform and tests inject both.

use std::time::Duration;

use mudwright_platform::{ActionRegistry, EnabledSets, InputMapper, InputSnapshot};
use mudwright_screens::{Changes, HoldFade, Pause, ScreenInput, Screens, StateClass, Views};
use mudwright_ui::{DrawList, Ui, Viewport};

use crate::localization::EngineTexts;
use crate::states::{Applied, Request, StateId, States};
use crate::timing::{Accumulator, TickSettings};
use crate::view::FrameView;

#[cfg(feature = "editor")]
mod play_input;
#[cfg(feature = "editor")]
pub use play_input::{InputHolder, PLAY_TEST_SET, PlayTestActions};

/// Whether this is a development build, which has freeze and step (ENG-LOOP-008). It
/// follows the core crate's choice of `debug_assertions`.
pub const DEVELOPMENT: bool = cfg!(debug_assertions);

/// A tick-debugging request, applied at the next frame's step 0 in request order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugRequest {
    Freeze,
    Unfreeze,
    Step,
}

/// What a tick receives.
pub struct TickCx<'a> {
    /// The tick's input snapshot: action values only.
    pub input: &'a InputSnapshot,
    /// The tick length, constant for the run.
    pub tick_length: Duration,
    /// The number of this tick in the run, from 0.
    pub tick: u64,
    /// The current state.
    pub states: &'a States,
    /// Transition requests made during the tick, resolved right after it.
    pub requests: &'a mut Vec<Request>,
}

/// What a frame's steps 1 to 3 do besides the driver's own work.
pub trait FrameSteps {
    /// Step 1: feed the frame's device events to the mapper, then let the screens read
    /// and consume the actions of their sets.
    fn input(&mut self, mapper: &mut InputMapper);
    /// Step 1, after [`Self::input`]: the frame's pointer and menu input for the screen
    /// holding input focus.
    fn screens(&mut self, _mapper: &mut InputMapper, _input: &mut ScreenInput<'_>) {}
    /// Step 1, after [`Self::input`], instead of [`Self::screens`] while the editor's panels
    /// hold mouse and keyboard in a play test: the frame's input for the panels.
    #[cfg(feature = "editor")]
    fn panels(&mut self, _mapper: &mut InputMapper) {}
    /// Step 2: apply worker results (ENG-CORE-041).
    fn results(&mut self) {}
    /// Step 3: one simulation tick.
    fn tick(&mut self, cx: &mut TickCx<'_>);
}

/// What one frame did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameReport {
    /// Ticks run.
    pub ticks: u32,
    /// Whether the frame was an entry frame.
    pub entry_frame: bool,
    /// The transitions applied, at step 0 and after ticks.
    pub applied: Vec<Applied>,
    /// The interpolation factor for render-extract.
    pub factor: f32,
}

/// The frame driver.
pub struct Runner {
    /// The state machine.
    pub states: States,
    accumulator: Accumulator,
    /// The input mapping.
    pub mapper: InputMapper,
    /// Requests made outside a tick, for the next step 0.
    requests: Vec<Request>,
    debug: Vec<DebugRequest>,
    frozen: bool,
    ticks: u64,
    enabled: EnabledSets,
    end_hold: bool,
    /// The registered screens and the screen stack.
    pub screens: Screens,
    /// The UI toolkit.
    pub ui: Ui,
    capture_change: Option<bool>,
    text_input_change: Option<bool>,
    /// The real time of the frame being run.
    frame_time: Duration,
    /// The window the last step 4 laid out in.
    viewport: Viewport,
    /// The Hold state's fade, drawn beneath the screens.
    hold: HoldFade,
    /// The messages screens show when the views bring none.
    texts: EngineTexts,
    /// Who holds mouse and keyboard during a play test.
    #[cfg(feature = "editor")]
    play_input: play_input::PlayInput,
}

impl Runner {
    /// A driver in Boot.
    pub fn new(states: States, registry: ActionRegistry, settings: TickSettings) -> Self {
        let mut runner = Self {
            states,
            accumulator: Accumulator::new(settings),
            mapper: InputMapper::new(registry),
            requests: Vec::new(),
            debug: Vec::new(),
            frozen: false,
            ticks: 0,
            enabled: EnabledSets::default(),
            end_hold: false,
            screens: Screens::new(),
            ui: Ui::new(),
            capture_change: None,
            text_input_change: None,
            frame_time: Duration::ZERO,
            viewport: Viewport::new(1, 1),
            hold: HoldFade::default(),
            texts: EngineTexts::new(),
            #[cfg(feature = "editor")]
            play_input: play_input::PlayInput::default(),
        };
        runner.update_sets();
        runner
    }

    /// Ends Hold at the next step 0, once the surroundings the player needs are loaded
    /// (ENG-LOOP-032).
    pub fn end_hold(&mut self) {
        self.end_hold = true;
    }

    /// Queues a request made outside a tick, for the next frame's step 0.
    pub fn request(&mut self, request: Request) {
        self.requests.push(request);
    }

    /// Queues a freeze, unfreeze, or step. In release builds they don't exist: the request
    /// is ignored with a warning.
    pub fn debug(&mut self, request: DebugRequest) {
        if DEVELOPMENT {
            self.debug.push(request);
        } else {
            log::warn!("{request:?} is not available in release builds");
        }
    }

    /// Installs the game's screens, with the current state's at the bottom of the stack.
    pub fn set_screens(&mut self, screens: Screens) {
        self.screens = screens;
        let names = self.states.decl(self.states.current()).screens.clone();
        let changes = self
            .screens
            .set_state(&names, false, self.mapper.captured());
        self.carry_out(changes);
    }

    /// The mouse capture the screens set since the last call, for the window to follow
    /// (ENG-UI-046). The mapper follows at once.
    pub fn take_capture_change(&mut self) -> Option<bool> {
        self.capture_change.take()
    }

    /// Takes the change of text input that the last step 4 made, which the mapper already
    /// follows, for the window's text input stream (ENG-PLAT, Text input).
    pub fn take_text_input_change(&mut self) -> Option<bool> {
        self.text_input_change.take()
    }

    /// Whether the simulation is frozen.
    pub fn frozen(&self) -> bool {
        self.frozen
    }

    /// Ticks run so far.
    pub fn tick_count(&self) -> u64 {
        self.ticks
    }

    /// The accumulator.
    pub fn accumulator(&self) -> &Accumulator {
        &self.accumulator
    }

    fn update_sets(&mut self) {
        let screens = self.screens.sets();
        let state = if screens.state {
            self.states.decl(self.states.current()).action_sets.clone()
        } else {
            Vec::new()
        };
        #[cfg_attr(not(feature = "editor"), expect(unused_mut))]
        let mut sets = EnabledSets {
            screens: screens.screens,
            state,
        };
        #[cfg(feature = "editor")]
        self.play_input.adjust(self.states.play_test(), &mut sets);
        if sets != self.enabled {
            self.mapper.enable(&sets);
            self.enabled = sets;
        }
    }

    /// Runs steps 0 to 3 of one frame, with `steps` supplying the frame's input, step 2,
    /// and the ticks.
    pub fn frame(&mut self, frame_time: Duration, steps: &mut dyn FrameSteps) -> FrameReport {
        let mut report = FrameReport::default();
        self.frame_time = frame_time;
        // Transitions run on real frame time, in every state (ENG-UI, Toolkit model).
        self.ui.set_frame_time(frame_time.as_secs_f32());
        // Step 0: Hold ending, the batch made outside a tick, then freeze, unfreeze, and
        // step.
        if std::mem::take(&mut self.end_hold)
            && let Some(applied) = self.states.end_hold()
        {
            self.after_transition(&applied, &mut report);
        }
        let batch = std::mem::take(&mut self.requests);
        if let Some(applied) = self.states.resolve(batch) {
            self.after_transition(&applied, &mut report);
        }
        let mut step = false;
        for request in std::mem::take(&mut self.debug) {
            match request {
                DebugRequest::Freeze => self.frozen = true,
                DebugRequest::Unfreeze => {
                    if self.frozen {
                        self.frozen = false;
                        if self.states.runs_ticks() {
                            report.entry_frame = true;
                        }
                    }
                }
                DebugRequest::Step => {
                    if step {
                        log::debug!("step ignored: one step per frame");
                    } else if !self.frozen || !self.states.runs_ticks() || report.entry_frame {
                        log::debug!(
                            "step ignored: the simulation isn't frozen in a state that runs ticks, or this is an entry frame"
                        );
                    } else {
                        step = true;
                    }
                }
            }
        }
        if step && report.entry_frame {
            log::debug!("step ignored: this frame is an entry frame");
            step = false;
        }
        if report.entry_frame {
            self.accumulator.enter();
        }

        // Step 1: input. Screens handle their edges first; the rest go to ticks.
        steps.input(&mut self.mapper);
        #[cfg(feature = "editor")]
        let panels = self.play_test_keys();
        #[cfg(not(feature = "editor"))]
        let panels = false;
        if !panels {
            steps.screens(&mut self.mapper, &mut self.screens.input(&mut self.ui));
        }
        #[cfg(feature = "editor")]
        if panels {
            steps.panels(&mut self.mapper);
        }
        self.mapper.route();
        let runs_ticks = self.states.runs_ticks();
        if !runs_ticks {
            self.mapper.discard_tick_edges();
        }

        // Step 2.
        steps.results();

        // Before step 3: the frame time becomes ticks.
        let due = if report.entry_frame || !runs_ticks {
            0
        } else if self.frozen {
            u32::from(step)
        } else {
            self.accumulator.advance(frame_time)
        };
        if step {
            self.accumulator.stepped();
        }

        // Step 3, with the application point after each tick.
        for _ in 0..due {
            let input = self.mapper.tick();
            let mut requests = Vec::new();
            let mut cx = TickCx {
                input: &input,
                tick_length: self.accumulator.settings().tick(),
                tick: self.ticks,
                states: &self.states,
                requests: &mut requests,
            };
            steps.tick(&mut cx);
            self.ticks += 1;
            report.ticks += 1;
            if let Some(applied) = self.states.resolve(requests) {
                self.after_transition(&applied, &mut report);
                if report.entry_frame {
                    self.accumulator.enter();
                }
                // No further tick in this frame (ENG-ARCH-030).
                break;
            }
        }
        report.factor = self.accumulator.factor();
        report
    }

    /// Step 4: the open screens declare their widgets from the bottom up, reading `views` with
    /// the device type the player last used, and are laid out, then the open and close
    /// requests made so far apply (ENG-UI, Screens and focus). The settings and binding
    /// changes they asked for wait in
    /// [`Screens::take_setting_requests`] and [`Screens::take_binding_requests`].
    pub fn ui_update<'v>(&mut self, viewport: Viewport, views: impl Into<Views<'v>>) {
        self.viewport = viewport;
        self.ui.begin_frame(viewport);
        // Input prompts show the device type the player last used (ENG-PLAT-014).
        let mut views = views.into().with_device(self.mapper.last_used());
        if views.texts.is_none() {
            views = views.with_texts(&self.texts);
        }
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        let state = match self.states.current() {
            StateId::PLAY => StateClass::Play,
            StateId::PAUSED => StateClass::Paused,
            _ => StateClass::Other,
        };
        let changes = self.screens.end_update(state, self.mapper.captured());
        self.carry_out(changes);
        // A focused text field turns text input on from the next step 1 (ENG-UI, Text); while
        // the panels hold input, theirs does.
        let field = self.screens.text_field_focused(&self.ui);
        #[cfg(feature = "editor")]
        let field = if self.play_input.panels_hold(self.states.play_test()) {
            self.play_input.field
        } else {
            field
        };
        if field != self.mapper.text_input() {
            self.mapper.set_text_input(field);
            self.text_input_change = Some(field);
        }
    }

    /// Render-extract's UI drawing for a frame of `view`, after step 4: the active screens,
    /// beneath them the Hold state's fade where the view draws it (ENG-LOOP, Hold), and
    /// nothing for a hidden window.
    pub fn draw_list(&mut self, view: FrameView) -> DrawList {
        if view == FrameView::Hidden {
            return DrawList::default();
        }
        let fade = view == (FrameView::Screens { fade: true });
        self.hold
            .draw(fade, self.frame_time, self.viewport, self.ui.draw_list())
    }

    /// Carries out a change of the screen stack: its state request for the next step 0, its
    /// mouse capture, and its action sets, which apply from the next step 1.
    fn carry_out(&mut self, changes: Changes) {
        let source = "pausing screen";
        match changes.pause {
            Some(Pause::Pause) => self.request(Request::to(StateId::PAUSED, source).0),
            Some(Pause::Resume) => self.request(Request::to(StateId::PLAY, source).0),
            None => {}
        }
        if let Some(captured) = changes.capture {
            #[cfg(feature = "editor")]
            if self.play_input.panels_hold(self.states.play_test()) {
                // The panels keep the mouse free; the game gets its capture back with input.
                self.play_input.game_capture = captured;
                self.update_sets();
                return;
            }
            self.set_captured(captured);
        }
        self.update_sets();
    }

    fn after_transition(&mut self, applied: &Applied, report: &mut FrameReport) {
        if applied.unloads_world {
            self.accumulator.reset();
        }
        if applied.entry_frame {
            report.entry_frame = true;
        }
        if !self.states.runs_ticks() {
            // Leaving a state that runs ticks discards the edges still queued for it.
            self.mapper.discard_tick_edges();
        }
        // Screens opened on top stay through transitions among Play, Paused, and Hold.
        let kept = [StateId::PLAY, StateId::PAUSED, StateId::HOLD];
        let keep = kept.contains(&applied.from) && kept.contains(&applied.to);
        // A play test starts with the game holding input and the panels shown.
        #[cfg(feature = "editor")]
        if applied.starts_play_test || !self.states.play_test() {
            self.play_input.reset();
        }
        let names = self.states.decl(applied.to).screens.clone();
        let changes = self.screens.set_state(&names, keep, self.mapper.captured());
        self.carry_out(changes);
        report.applied.push(applied.clone());
    }

    fn set_captured(&mut self, captured: bool) {
        self.mapper.set_captured(captured);
        self.capture_change = Some(captured);
    }
}

#[cfg(feature = "editor")]
impl Runner {
    /// Enables the play-test keys; without them, the game holds input throughout a play
    /// test.
    pub fn set_play_test_actions(&mut self, actions: PlayTestActions) {
        self.play_input.actions = Some(actions);
        self.update_sets();
    }

    /// Who holds mouse and keyboard; outside a play test, always the game.
    pub fn input_holder(&self) -> InputHolder {
        if self.play_input.panels_hold(self.states.play_test()) {
            InputHolder::Panels
        } else {
            InputHolder::Game
        }
    }

    /// Whether the panels are hidden, so the viewport fills the window.
    pub fn panels_hidden(&self) -> bool {
        self.states.play_test() && self.play_input.hidden
    }

    /// Tells the runner whether a panel's text field has focus, which turns text input on
    /// while the panels hold input.
    pub fn set_panel_field_focused(&mut self, focused: bool) {
        self.play_input.field = focused;
    }

    /// Step 1's play-test keys; returns whether the panels hold input for the rest of it.
    fn play_test_keys(&mut self) -> bool {
        let play_test = self.states.play_test();
        let pressed = self.play_input.read_keys(play_test, &mut self.mapper);
        if pressed.changed {
            if self.play_input.panels_hold(play_test) {
                self.play_input.game_capture = self.mapper.captured();
                self.set_captured(false);
            } else {
                self.set_captured(self.play_input.game_capture);
            }
            self.update_sets();
        }
        if pressed.stop {
            self.request(Request::to(StateId::EDIT, "play test stop key").0);
        }
        self.play_input.panels_hold(play_test)
    }
}

#[cfg(test)]
mod tests;
