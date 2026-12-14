//! Input during a play test: mouse and keyboard go either to the game or to the editor's
//! panels, never to both, and keys toggle that, hide the panels, and stop the play test
//! (ENG-EDIT, Play tests).

use mudwright_platform::{
    ActionId, ActionRegistry, ActionSetId, Binding, Bindings, DeviceType, EnabledSets, InputMapper,
    Scancode, Slot, ValueType,
};

/// The name of the play-test action set.
pub const PLAY_TEST_SET: &str = "editor_play_test";

/// The play-test action set, which the runner enables during a play test ahead of every
/// other set but the engine's. Its bindings can be changed like any other set's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayTestActions {
    /// The set.
    pub set: ActionSetId,
    /// Toggles whether the game or the panels hold mouse and keyboard.
    pub toggle_input: ActionId,
    /// Hides or shows the panels.
    pub hide_panels: ActionId,
    /// Stops the play test.
    pub stop: ActionId,
}

impl PlayTestActions {
    /// Registers the set and its actions.
    pub fn register(registry: &mut ActionRegistry) -> Self {
        let set = registry.add_set(PLAY_TEST_SET);
        let mut add = |name| registry.add_action(set, name, ValueType::Button, false);
        Self {
            set,
            toggle_input: add("toggle_input"),
            hide_panels: add("hide_panels"),
            stop: add("stop"),
        }
    }

    /// Gives each action without a keyboard binding its default: F1 toggles input, F11
    /// hides the panels, and F12 stops the play test. Function keys reach actions while a
    /// text field has focus (ENG-PLAT, Text input).
    pub fn bind_defaults(&self, bindings: &mut Bindings) {
        let defaults = [
            (self.toggle_input, Scancode::F1),
            (self.hide_panels, Scancode::F11),
            (self.stop, Scancode::F12),
        ];
        for (action, key) in defaults {
            let bound = [Slot::Primary, Slot::Secondary].iter().any(|&s| {
                bindings
                    .of(action)
                    .get(DeviceType::KeyboardMouse, s)
                    .is_some()
            });
            if !bound {
                bindings.set(action, Slot::Primary, Some(Binding::key(key)));
            }
        }
    }
}

/// Who holds mouse and keyboard during a play test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputHolder {
    /// The game: input reaches its screens and the simulation as in Play.
    #[default]
    Game,
    /// The editor's panels: the game takes no input.
    Panels,
}

/// What the play-test keys did in one frame.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct KeysPressed {
    /// The holder changed.
    pub changed: bool,
    /// The stop key was pressed.
    pub stop: bool,
}

/// The runner's play-test input state.
#[derive(Debug, Default)]
pub(super) struct PlayInput {
    pub actions: Option<PlayTestActions>,
    pub holder: InputHolder,
    pub hidden: bool,
    /// A panel's text field has focus.
    pub field: bool,
    /// The mouse capture the game's screens ask for while the panels hold input.
    pub game_capture: bool,
}

impl PlayInput {
    /// Back to the state a play test starts in: the game holds input, the panels show.
    pub fn reset(&mut self) {
        self.holder = InputHolder::Game;
        self.hidden = false;
    }

    /// Whether the panels hold input in a running play test.
    pub fn panels_hold(&self, play_test: bool) -> bool {
        play_test && self.actions.is_some() && self.holder == InputHolder::Panels
    }

    /// The sets enabled during a play test: the play-test set first, then, while the game
    /// holds input, the screens' and the state's.
    pub fn adjust(&self, play_test: bool, sets: &mut EnabledSets) {
        let Some(actions) = self.actions.filter(|_| play_test) else {
            return;
        };
        if self.holder == InputHolder::Panels {
            sets.screens.clear();
            sets.state.clear();
        }
        sets.screens.insert(0, vec![actions.set]);
    }

    /// Reads and consumes the frame's play-test key presses, and applies the toggle and the
    /// hide key.
    pub fn read_keys(&mut self, play_test: bool, mapper: &mut InputMapper) -> KeysPressed {
        let mut pressed = KeysPressed::default();
        let Some(actions) = self.actions.filter(|_| play_test) else {
            return pressed;
        };
        let before = self.holder;
        let presses = |mapper: &mut InputMapper, action| {
            let n = mapper.read(action).presses;
            mapper.consume(action);
            n
        };
        for _ in 0..presses(mapper, actions.toggle_input) {
            self.holder = match self.holder {
                InputHolder::Game => {
                    // The panels can't take input while hidden, so they show.
                    self.hidden = false;
                    InputHolder::Panels
                }
                InputHolder::Panels => InputHolder::Game,
            };
        }
        for _ in 0..presses(mapper, actions.hide_panels) {
            self.hidden = !self.hidden;
            if self.hidden {
                self.holder = InputHolder::Game;
            }
        }
        pressed.stop = presses(mapper, actions.stop) > 0;
        pressed.changed = self.holder != before;
        pressed
    }
}
