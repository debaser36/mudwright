//! The screen stack: registration, open and close requests applied at the end of step 4,
//! the state's screens at the bottom, input focus, action sets, pausing, and mouse capture
//! (ENG-UI, Screens and focus).

use mudwright_core::math::Vec2;
use mudwright_platform::{ActionSetId, PointerEvent};
use mudwright_ui::{Screen, Ui};

use crate::settings::{SettingRequest, SettingsView};

/// How a screen takes input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenKind {
    /// Takes input focus and blocks the pointer and focus of the screens below it.
    Modal,
    /// Never takes focus or the pointer.
    Overlay,
}

/// What a screen declares about itself (ENG-UI, Screens and focus).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenDecl {
    /// Modal or overlay.
    pub kind: ScreenKind,
    /// The action sets it enables while open, in priority order.
    pub action_sets: Vec<ActionSetId>,
    /// Whether it pauses the game while open.
    pub pauses: bool,
    /// For a modal screen: whether the action sets of the screens below it and of the state
    /// stay enabled.
    pub passes_input: bool,
}

impl ScreenDecl {
    /// A modal screen without action sets that neither pauses nor passes input.
    pub fn modal() -> Self {
        Self {
            kind: ScreenKind::Modal,
            action_sets: Vec::new(),
            pauses: false,
            passes_input: false,
        }
    }

    /// An overlay without action sets.
    pub fn overlay() -> Self {
        Self {
            kind: ScreenKind::Overlay,
            ..Self::modal()
        }
    }

    /// The same screen enabling these action sets.
    pub fn sets(mut self, sets: Vec<ActionSetId>) -> Self {
        self.action_sets = sets;
        self
    }

    /// The same screen, pausing the game while open.
    pub fn pausing(mut self) -> Self {
        self.pauses = true;
        self
    }

    /// The same screen, passing input to the screens below it and to the state.
    pub fn passing_input(mut self) -> Self {
        self.passes_input = true;
        self
    }
}

/// A screen's code: declares its widget tree in step 4.
pub trait ScreenCode {
    /// Declares the screen's widgets for this frame.
    fn declare(&mut self, cx: &mut ScreenCx<'_>, screen: &mut Screen<'_>);
}

impl<F: FnMut(&mut ScreenCx<'_>, &mut Screen<'_>)> ScreenCode for F {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, screen: &mut Screen<'_>) {
        self(cx, screen);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Request {
    Open(String),
    Close(String),
}

/// What a screen's declaration reads and can do besides declaring widgets.
pub struct ScreenCx<'a> {
    requests: &'a mut Vec<Request>,
    settings: &'a dyn SettingsView,
    setting_requests: &'a mut Vec<SettingRequest>,
}

impl<'a> ScreenCx<'a> {
    /// The player settings, as they are at the start of step 4.
    pub fn settings(&self) -> &'a dyn SettingsView {
        self.settings
    }

    /// Asks for a change of the settings, which the facade carries out at the end of step 4,
    /// so the next frame's declarations see it (ENG-UI, Settings mechanism).
    pub fn change_setting(&mut self, request: SettingRequest) {
        self.setting_requests.push(request);
    }

    /// Requests that a registered screen open on top of the stack.
    pub fn open(&mut self, name: &str) {
        self.requests.push(Request::Open(name.to_owned()));
    }

    /// Requests that an open screen close.
    pub fn close(&mut self, name: &str) {
        self.requests.push(Request::Close(name.to_owned()));
    }
}

/// The application state as pausing screens see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateClass {
    /// The Play state.
    Play,
    /// The Paused state.
    Paused,
    /// Any other state.
    Other,
}

/// A state request that pausing screens make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    /// The first pausing screen opened in Play: request Paused.
    Pause,
    /// The last pausing screen closed in the Paused it requested: request Play.
    Resume,
}

/// What changing the stack asks of the facade.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changes {
    /// A state request to make.
    pub pause: Option<Pause>,
    /// Mouse capture to set: off when the first modal screen opened during capture, on when
    /// the last one closed.
    pub capture: Option<bool>,
}

/// The action sets the open screens enable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenSets {
    /// The sets of each enabled screen, the top screen first.
    pub screens: Vec<Vec<ActionSetId>>,
    /// Whether the state's sets stay enabled: no modal screen that blocks input is open.
    pub state: bool,
}

struct Registered {
    name: String,
    decl: ScreenDecl,
    code: Box<dyn ScreenCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Open {
    /// Index into the registered screens.
    screen: usize,
    /// Opened on top, rather than one of the state's screens.
    opened: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counts {
    modal: usize,
    pausing: usize,
}

/// The registered screens and the screen stack.
#[derive(Default)]
pub struct Screens {
    registered: Vec<Registered>,
    /// The open screens, the bottom first.
    stack: Vec<Open>,
    requests: Vec<Request>,
    setting_requests: Vec<SettingRequest>,
    /// While a modal screen is open: whether capture was on when the first of them opened.
    capture: Option<bool>,
    /// Whether the pausing screens requested the current pause.
    paused: bool,
}

impl Screens {
    /// No screens registered or open.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a screen under a unique name; a screen registered under a name taken
    /// replaces the earlier one, so a game can replace any default screen (ENG-UI-003).
    pub fn register(&mut self, name: &str, decl: ScreenDecl, code: impl ScreenCode + 'static) {
        let entry = Registered {
            name: name.to_owned(),
            decl,
            code: Box::new(code),
        };
        match self.index(name) {
            Some(i) => self.registered[i] = entry,
            None => self.registered.push(entry),
        }
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.registered.iter().position(|r| r.name == name)
    }

    fn decl(&self, open: Open) -> &ScreenDecl {
        &self.registered[open.screen].decl
    }

    /// Requests that a registered screen open on top of the stack, at the end of step 4.
    pub fn open(&mut self, name: &str) {
        self.requests.push(Request::Open(name.to_owned()));
    }

    /// Requests that an open screen close, at the end of step 4.
    pub fn close(&mut self, name: &str) {
        self.requests.push(Request::Close(name.to_owned()));
    }

    /// Whether the screen is open.
    pub fn is_open(&self, name: &str) -> bool {
        self.names().any(|n| n == name)
    }

    /// The open screens' names, the bottom first.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.stack
            .iter()
            .map(|o| self.registered[o.screen].name.as_str())
    }

    /// The screen holding input focus: the topmost modal screen.
    pub fn focus_holder(&self) -> Option<&str> {
        self.stack
            .iter()
            .rev()
            .find(|&&o| self.decl(o).kind == ScreenKind::Modal)
            .map(|o| self.registered[o.screen].name.as_str())
    }

    /// The action sets the open screens enable: those of each screen from the top down to the
    /// first modal screen that doesn't pass input, which also disables the state's
    /// (ENG-UI-012).
    pub fn sets(&self) -> ScreenSets {
        let mut screens = Vec::new();
        for &open in self.stack.iter().rev() {
            let decl = self.decl(open);
            screens.push(decl.action_sets.clone());
            if decl.kind == ScreenKind::Modal && !decl.passes_input {
                return ScreenSets {
                    screens,
                    state: false,
                };
            }
        }
        ScreenSets {
            screens,
            state: true,
        }
    }

    /// Step 1's input for the screens, routed to the screen holding input focus.
    pub fn input<'a>(&'a self, ui: &'a mut Ui) -> ScreenInput<'a> {
        ScreenInput {
            holder: self.focus_holder(),
            ui,
        }
    }

    /// Step 4: declares the open screens from the bottom up, reading `settings`. Their open
    /// and close requests wait for [`Self::end_update`], and their setting requests for
    /// [`Self::take_setting_requests`].
    pub fn declare(&mut self, ui: &mut Ui, settings: &dyn SettingsView) {
        for &open in &self.stack {
            let Registered { name, code, .. } = &mut self.registered[open.screen];
            let mut cx = ScreenCx {
                requests: &mut self.requests,
                settings,
                setting_requests: &mut self.setting_requests,
            };
            ui.declare(name, |screen| code.declare(&mut cx, screen));
        }
    }

    /// The end of step 4: the changes of the settings that screens asked for, in the order
    /// asked, for the facade to carry out with [`crate::Settings::request`].
    pub fn take_setting_requests(&mut self) -> Vec<SettingRequest> {
        std::mem::take(&mut self.setting_requests)
    }

    /// The end of step 4: applies the open and close requests in the order made. The opened
    /// screens' sets apply from the next frame's step 1, they are first declared in the next
    /// step 4, and their widgets take input from the frame after (ENG-UI-014).
    pub fn end_update(&mut self, state: StateClass, captured: bool) -> Changes {
        let before = self.counts();
        for request in std::mem::take(&mut self.requests) {
            match request {
                Request::Open(name) => self.push(&name),
                Request::Close(name) => self.remove(&name),
            }
        }
        self.settle(before, state, captured)
    }

    fn push(&mut self, name: &str) {
        let Some(screen) = self.index(name) else {
            log::warn!("screen `{name}` isn't registered, so it doesn't open");
            return;
        };
        if self.stack.iter().any(|o| o.screen == screen) {
            log::debug!("screen `{name}` is already open");
            return;
        }
        self.stack.push(Open {
            screen,
            opened: true,
        });
    }

    fn remove(&mut self, name: &str) {
        let Some(i) = self
            .stack
            .iter()
            .position(|o| self.registered[o.screen].name == name)
        else {
            log::debug!("screen `{name}` isn't open");
            return;
        };
        if self.stack[i].opened {
            self.stack.remove(i);
        } else {
            log::warn!("screen `{name}` belongs to the state, so it closes only with the state");
        }
    }

    /// A state transition: the new state's screens replace the old one's at the bottom. Screens
    /// opened on top stay open when `keep_opened`, for transitions among Play, Paused, and
    /// Hold (ENG-UI-044), and close otherwise.
    pub fn set_state(&mut self, screens: &[String], keep_opened: bool, captured: bool) -> Changes {
        let before = self.counts();
        let mut stack = Vec::with_capacity(screens.len());
        for name in screens {
            match self.index(name) {
                Some(screen) => stack.push(Open {
                    screen,
                    opened: false,
                }),
                None => log::warn!("the state's screen `{name}` isn't registered"),
            }
        }
        if keep_opened {
            for &open in &self.stack {
                if open.opened && !stack.iter().any(|o| o.screen == open.screen) {
                    stack.push(open);
                }
            }
        }
        self.stack = stack;
        self.settle(before, StateClass::Other, captured)
    }

    fn counts(&self) -> Counts {
        let mut counts = Counts {
            modal: 0,
            pausing: 0,
        };
        for &open in &self.stack {
            let decl = self.decl(open);
            if decl.kind == ScreenKind::Modal {
                counts.modal += 1;
            }
            if open.opened && decl.pauses {
                counts.pausing += 1;
            }
        }
        counts
    }

    /// What a change of the stack from `before` asks for: the pausing of ENG-UI-013 and the
    /// mouse capture of ENG-UI-046.
    fn settle(&mut self, before: Counts, state: StateClass, captured: bool) -> Changes {
        let after = self.counts();
        let mut changes = Changes::default();
        if before.pausing == 0 && after.pausing > 0 {
            if state == StateClass::Play {
                self.paused = true;
                changes.pause = Some(Pause::Pause);
            }
        } else if before.pausing > 0
            && after.pausing == 0
            && std::mem::take(&mut self.paused)
            && state == StateClass::Paused
        {
            changes.pause = Some(Pause::Resume);
        }
        if before.modal == 0 && after.modal > 0 {
            self.capture = Some(captured);
            if captured {
                changes.capture = Some(false);
            }
        } else if before.modal > 0 && after.modal == 0 && self.capture.take() == Some(true) {
            changes.capture = Some(true);
        }
        changes
    }
}

/// Step 1's pointer and navigation input for the screens: only the screen holding input focus
/// receives it (ENG-UI-011).
pub struct ScreenInput<'a> {
    holder: Option<&'a str>,
    ui: &'a mut Ui,
}

impl ScreenInput<'_> {
    /// The screen holding input focus, if any.
    pub fn holder(&self) -> Option<&str> {
        self.holder
    }

    /// A navigate input, +y up.
    pub fn navigate(&mut self, input: Vec2) {
        if let Some(screen) = self.holder {
            self.ui.navigate(screen, input);
        }
    }

    /// A confirm input.
    pub fn confirm(&mut self) {
        if let Some(screen) = self.holder {
            self.ui.confirm(screen);
        }
    }

    /// Pointer input, in physical pixels.
    pub fn pointer(&mut self, event: &PointerEvent) {
        if let Some(screen) = self.holder {
            self.ui.pointer(screen, event);
        }
    }
}

#[cfg(test)]
mod tests;
