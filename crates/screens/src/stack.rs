//! The screen stack: registration, open and close requests applied at the end of step 4,
//! the state's screens at the bottom, input focus, action sets, pausing, and mouse capture
//! (ENG-UI, Screens and focus).

use mudwright_core::math::{Quat, Vec2, Vec3};
use mudwright_ecs::World;
use mudwright_platform::{
    ActionId, ActionSetId, DeviceEvent, DeviceId, DeviceType, JoystickGuid, PlatformEvent,
    PointerEvent, Scancode,
};
use mudwright_ui::{Clipboard, Edit, Screen, Ui};
use mudwright_world::{UiCommand, take_refusal};

use crate::boot_screen::BootView;
use crate::menu_screens::MenuRequest;
use crate::mod_list_screen::ModListView;
use crate::performance_overlay::FrameReadout;
use crate::rebinding::{BindingRequest, Pressed, Rebinding};
use crate::save_screen::{SaveRequest, SaveView};
use crate::settings::{SettingRequest, SettingsView};
use crate::texts::{ShownTexts, Texts};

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

/// The main view's camera as screens see it: where it is in the world's space and which
/// way it looks, down its local -Z axis (ENG-REN, Cameras and views).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewCamera {
    /// The position.
    pub position: Vec3,
    /// The orientation.
    pub rotation: Quat,
}

impl ViewCamera {
    /// The direction it looks in.
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }
}

/// What screens read while they declare their widgets.
#[derive(Clone, Copy)]
pub struct Views<'a> {
    /// The player settings.
    pub settings: &'a dyn SettingsView,
    /// The bindings the rebinding screens show and change, where the facade has them.
    pub rebinding: Option<&'a Rebinding>,
    /// The world, as it is after the frame's last tick, where one is loaded.
    pub world: Option<&'a World>,
    /// The main view's camera, where the world is drawn.
    pub camera: Option<ViewCamera>,
    /// The save list and the save check, where the facade has them.
    pub saves: Option<&'a SaveView>,
    /// The run's mod list, where the facade has it.
    pub mods: Option<&'a ModListView>,
    /// Boot's mod cook, while one runs.
    pub boot: Option<&'a BootView>,
    /// The device type the player last used, which input prompts show (ENG-PLAT-014).
    pub device: DeviceType,
    /// The messages screens show by text key, where the facade has them.
    pub texts: Option<&'a dyn Texts>,
    /// Whether the build has the editor, so the main menu offers it (ENG-GOAL-017).
    pub editor: bool,
    /// The last finished frame's times, which the performance overlay shows, where the
    /// facade measures them.
    pub frame: Option<FrameReadout>,
}

impl<'a> Views<'a> {
    /// The settings, without bindings.
    pub fn new(settings: &'a dyn SettingsView) -> Self {
        Self {
            settings,
            rebinding: None,
            world: None,
            camera: None,
            saves: None,
            mods: None,
            boot: None,
            device: DeviceType::KeyboardMouse,
            texts: None,
            editor: false,
            frame: None,
        }
    }

    /// The same views with the messages screens show by text key.
    pub fn with_texts(mut self, texts: &'a dyn Texts) -> Self {
        self.texts = Some(texts);
        self
    }

    /// The same views with the bindings.
    pub fn with_rebinding(mut self, rebinding: &'a Rebinding) -> Self {
        self.rebinding = Some(rebinding);
        self
    }

    /// The same views with the world.
    pub fn with_world(mut self, world: &'a World) -> Self {
        self.world = Some(world);
        self
    }

    /// The same views with the main view's camera.
    pub fn with_camera(mut self, camera: ViewCamera) -> Self {
        self.camera = Some(camera);
        self
    }

    /// The same views with the save list and the save check.
    pub fn with_saves(mut self, saves: &'a SaveView) -> Self {
        self.saves = Some(saves);
        self
    }

    /// The same views with the run's mod list.
    pub fn with_mods(mut self, mods: &'a ModListView) -> Self {
        self.mods = Some(mods);
        self
    }

    /// The same views with Boot's mod cook.
    pub fn with_boot(mut self, boot: &'a BootView) -> Self {
        self.boot = Some(boot);
        self
    }

    /// The same views in a build with the editor, or without it.
    pub fn with_editor(mut self, editor: bool) -> Self {
        self.editor = editor;
        self
    }

    /// The same views with the last finished frame's times.
    pub fn with_frame(mut self, frame: FrameReadout) -> Self {
        self.frame = Some(frame);
        self
    }

    /// The same views with the device type the player last used.
    pub fn with_device(mut self, device: DeviceType) -> Self {
        self.device = device;
        self
    }
}

impl<'a, S: SettingsView> From<&'a S> for Views<'a> {
    fn from(settings: &'a S) -> Self {
        Self::new(settings)
    }
}

/// Step 1's input for one screen's next declaration.
#[derive(Debug, Clone, Default)]
struct Inbox {
    back: bool,
    pressed: Option<Pressed>,
    /// The screen's own actions pressed, once per press, in order.
    actions: Vec<ActionId>,
}

/// What a screen's declaration reads and can do besides declaring widgets.
pub struct ScreenCx<'a> {
    screen: &'a str,
    requests: &'a mut Vec<Request>,
    commands: &'a mut Vec<UiCommand>,
    views: Views<'a>,
    setting_requests: &'a mut Vec<SettingRequest>,
    binding_requests: &'a mut Vec<BindingRequest>,
    save_requests: &'a mut Vec<SaveRequest>,
    menu_requests: &'a mut Vec<MenuRequest>,
    handles_back: &'a mut bool,
    listens: &'a mut bool,
    opened: bool,
    inbox: Inbox,
}

impl<'a> ScreenCx<'a> {
    /// The player settings, as they are at the start of step 4.
    pub fn settings(&self) -> &'a dyn SettingsView {
        self.views.settings
    }

    /// Asks for a change of the settings, which the facade carries out at the end of step 4,
    /// so the next frame's declarations see it (ENG-UI, Settings mechanism).
    pub fn change_setting(&mut self, request: SettingRequest) {
        self.setting_requests.push(request);
    }

    /// The last finished frame's times, where the facade measures them.
    pub fn frame(&self) -> Option<FrameReadout> {
        self.views.frame
    }

    /// The bindings, as they are at the start of step 4, where the facade has them.
    pub fn rebinding(&self) -> Option<&'a Rebinding> {
        self.views.rebinding
    }

    /// The world, as it is after the frame's last tick, where one is loaded. Screens change
    /// it only through UI commands, apart from taking what waits for them, such as
    /// notifications.
    pub fn world(&self) -> Option<&'a World> {
        self.views.world
    }

    /// The main view's camera, as of the frame's last tick, where the world is drawn.
    pub fn camera(&self) -> Option<ViewCamera> {
        self.views.camera
    }

    /// Whether the build has the editor, which the main menu then offers.
    pub fn editor(&self) -> bool {
        self.views.editor
    }

    /// The device type the player last used, as of the frame's step 1.
    pub fn last_used(&self) -> DeviceType {
        self.views.device
    }

    /// How text keys show in the current language (ENG-LOC-001); without the facade's
    /// messages, as the keys themselves.
    pub fn texts(&self) -> ShownTexts<'a> {
        self.views.texts.map_or(ShownTexts::keys(), ShownTexts::new)
    }

    /// Asks for a change of the bindings, which the facade carries out at the end of step 4.
    pub fn change_binding(&mut self, request: BindingRequest) {
        self.binding_requests.push(request);
    }

    /// The save list and the save check, as they are at the start of step 4, where the
    /// facade has them.
    pub fn saves(&self) -> Option<&'a SaveView> {
        self.views.saves
    }

    /// The run's mod list, where the facade has it.
    pub fn mods(&self) -> Option<&'a ModListView> {
        self.views.mods
    }

    /// Boot's mod cook, while one runs.
    pub fn boot(&self) -> Option<&'a BootView> {
        self.views.boot
    }

    /// Asks for a save, a deletion, or a step of loading, which the facade carries out at
    /// the end of step 4, so the next frame's declarations see the result.
    pub fn request_save(&mut self, request: SaveRequest) {
        self.save_requests.push(request);
    }

    /// Asks for a new game, the main menu, the editor, or Exit, which the facade carries out at the end
    /// of step 4 (ENG-UI, Main menu and pause menu).
    pub fn request_menu(&mut self, request: MenuRequest) {
        self.menu_requests.push(request);
    }

    /// Whether this is the screen's first declaration since it opened.
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// Issues a UI command, which the facade queues for the next tick in a state that runs
    /// ticks and applies at the end of step 4 in one that doesn't (ENG-LOOP, Pre-tick queue).
    pub fn command(&mut self, command: UiCommand) {
        self.commands.push(command.from_screen(self.screen));
    }

    /// The reason of the latest command this screen issued that was refused, such as by the
    /// transfer check, once; `None` if none was refused since the last call.
    pub fn refusal(&self) -> Option<String> {
        self.views.world.and_then(|w| take_refusal(w, self.screen))
    }

    /// Declares that the screen handles back itself: until its next declaration, back
    /// doesn't close it and reaches it through [`Self::back`] instead (ENG-UI, Screens and
    /// focus).
    pub fn handle_back(&mut self) {
        *self.handles_back = true;
    }

    /// Declares that the screen listens for the next pressed input: until its next
    /// declaration, it handles back itself, takes no navigation, confirm, or pointer input,
    /// and receives the first input pressed through [`Self::pressed`].
    pub fn listen(&mut self) {
        *self.listens = true;
    }

    /// Whether back was pressed since the previous declaration, while the screen handled it.
    pub fn back(&self) -> bool {
        self.inbox.back
    }

    /// The first input pressed since the previous declaration, while the screen listened.
    pub fn pressed(&self) -> Option<Pressed> {
        self.inbox.pressed
    }

    /// How often one of the screen's own actions, routed by [`ScreenInput::action`], was
    /// pressed since the previous declaration.
    pub fn presses(&self, action: ActionId) -> usize {
        self.inbox.actions.iter().filter(|&&a| a == action).count()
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
    /// Declared in its latest declaration: it handles back itself.
    handles_back: bool,
    /// Declared in its latest declaration: it listens for the next pressed input.
    listens: bool,
    /// Opened since its latest declaration.
    opened: bool,
    inbox: Inbox,
}

impl Registered {
    /// Forgets what an earlier opening declared and received.
    fn reset(&mut self) {
        self.handles_back = false;
        self.listens = false;
        self.opened = true;
        self.inbox = Inbox::default();
    }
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
    commands: Vec<UiCommand>,
    setting_requests: Vec<SettingRequest>,
    binding_requests: Vec<BindingRequest>,
    save_requests: Vec<SaveRequest>,
    menu_requests: Vec<MenuRequest>,
    /// The connected joysticks' GUIDs, for the inputs a listening screen receives.
    joysticks: Vec<(DeviceId, JoystickGuid)>,
    /// The Ctrl keys held, for a text field's clipboard shortcuts.
    ctrl: [bool; 2],
    /// While a modal screen is open: whether capture was on when the first of them opened.
    capture: Option<bool>,
    /// Whether the pausing screens requested the current pause.
    paused: bool,
    /// The screens every state shows above its own, such as the notification overlay.
    every_state: Vec<String>,
    /// The transfer's carrier the latest step 4 saw, so a transfer opens the inventory once.
    pub(crate) transfer: Option<u64>,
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
            handles_back: false,
            listens: false,
            opened: true,
            inbox: Inbox::default(),
        };
        match self.index(name) {
            Some(i) => self.registered[i] = entry,
            None => self.registered.push(entry),
        }
    }

    /// Shows a registered screen in every state, above the state's own screens, from the next
    /// state transition on, such as an overlay that draws in every state (ENG-UI,
    /// Notifications). Like a state's screen, it closes only with the states.
    pub fn show_in_every_state(&mut self, name: &str) {
        if !self.every_state.iter().any(|n| n == name) {
            self.every_state.push(name.to_owned());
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
        self.holder()
            .map(|o| self.registered[o.screen].name.as_str())
    }

    fn holder(&self) -> Option<Open> {
        self.stack
            .iter()
            .rev()
            .find(|&&o| self.decl(o).kind == ScreenKind::Modal)
            .copied()
    }

    /// The screen holding input focus, unless it listens for the next pressed input.
    fn widget_input_holder(&self) -> Option<&str> {
        let open = self.holder()?;
        let screen = &self.registered[open.screen];
        (!screen.listens).then_some(screen.name.as_str())
    }

    /// Whether a text field of the screen holding input focus has focus after the last step
    /// 4, which turns the platform's text input stream on (ENG-UI, Text).
    pub fn text_field_focused(&self, ui: &Ui) -> bool {
        self.widget_input_holder()
            .is_some_and(|screen| ui.caret_rect(screen).is_some())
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
    pub fn input<'a>(&'a mut self, ui: &'a mut Ui) -> ScreenInput<'a> {
        ScreenInput { screens: self, ui }
    }

    /// Step 4: declares the open screens from the bottom up, reading `views`. Their open and
    /// close requests wait for [`Self::end_update`], their UI commands for
    /// [`Self::take_commands`], their setting requests for [`Self::take_setting_requests`],
    /// their binding requests for [`Self::take_binding_requests`], and their save requests
    /// for [`Self::take_save_requests`], and their menu requests for
    /// [`Self::take_menu_requests`].
    pub fn declare<'v>(&mut self, ui: &mut Ui, views: impl Into<Views<'v>>) {
        let views = views.into();
        for &open in &self.stack {
            let Registered {
                name,
                code,
                handles_back,
                listens,
                opened,
                inbox,
                ..
            } = &mut self.registered[open.screen];
            *handles_back = false;
            *listens = false;
            let mut cx = ScreenCx {
                screen: name,
                requests: &mut self.requests,
                commands: &mut self.commands,
                views,
                setting_requests: &mut self.setting_requests,
                binding_requests: &mut self.binding_requests,
                save_requests: &mut self.save_requests,
                menu_requests: &mut self.menu_requests,
                handles_back,
                listens,
                opened: std::mem::take(opened),
                inbox: std::mem::take(inbox),
            };
            ui.declare(name, |screen| code.declare(&mut cx, screen));
        }
    }

    /// The end of step 4: the UI commands that screens issued, in the order issued, for the
    /// facade to queue or apply.
    pub fn take_commands(&mut self) -> Vec<UiCommand> {
        std::mem::take(&mut self.commands)
    }

    /// The end of step 4: the changes of the settings that screens asked for, in the order
    /// asked, for the facade to carry out with [`crate::Settings::request`].
    pub fn take_setting_requests(&mut self) -> Vec<SettingRequest> {
        std::mem::take(&mut self.setting_requests)
    }

    /// The end of step 4: the changes of the bindings that screens asked for, in the order
    /// asked, for the facade to carry out with [`Rebinding::request`].
    pub fn take_binding_requests(&mut self) -> Vec<BindingRequest> {
        std::mem::take(&mut self.binding_requests)
    }

    /// The end of step 4: the saves, deletions, and steps of loading that screens asked for,
    /// in the order asked, for the facade to carry out (ENG-UI, Save and load).
    pub fn take_save_requests(&mut self) -> Vec<SaveRequest> {
        std::mem::take(&mut self.save_requests)
    }

    /// The end of step 4: the new game, main menu, and Exit requests that the menus made, in
    /// the order made, for the facade to carry out.
    pub fn take_menu_requests(&mut self) -> Vec<MenuRequest> {
        std::mem::take(&mut self.menu_requests)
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
        self.registered[screen].reset();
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

    /// A state transition: the new state's screens, then those shown in every state, replace
    /// the old ones at the bottom. Screens opened on top stay open when `keep_opened`, for
    /// transitions among Play, Paused, and Hold (ENG-UI-044), and close otherwise.
    pub fn set_state(&mut self, screens: &[String], keep_opened: bool, captured: bool) -> Changes {
        let before = self.counts();
        let mut stack: Vec<Open> = Vec::with_capacity(screens.len() + self.every_state.len());
        for name in screens.iter().chain(&self.every_state) {
            match self.index(name) {
                Some(screen) if stack.iter().any(|o| o.screen == screen) => {}
                Some(screen) => {
                    if !self.stack.iter().any(|o| o.screen == screen) {
                        self.registered[screen].reset();
                    }
                    stack.push(Open {
                        screen,
                        opened: false,
                    });
                }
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

/// Step 1's pointer, navigation, and back input for the screens: only the screen holding input
/// focus receives it (ENG-UI-011). A screen that listens for the next pressed input receives
/// that instead of navigation, confirm, and pointer input.
pub struct ScreenInput<'a> {
    screens: &'a mut Screens,
    ui: &'a mut Ui,
}

impl ScreenInput<'_> {
    /// The screen holding input focus, if any.
    pub fn holder(&self) -> Option<&str> {
        self.screens.focus_holder()
    }

    /// A navigate input, +y up.
    pub fn navigate(&mut self, input: Vec2) {
        if let Some(screen) = self.screens.widget_input_holder() {
            self.ui.navigate(screen, input);
        }
    }

    /// A confirm input.
    pub fn confirm(&mut self) {
        if let Some(screen) = self.screens.widget_input_holder() {
            self.ui.confirm(screen);
        }
    }

    /// Pointer input, in physical pixels.
    pub fn pointer(&mut self, event: &PointerEvent) {
        if let Some(screen) = self.screens.widget_input_holder() {
            self.ui.pointer(screen, event);
        }
    }

    /// A back input: closes the topmost modal screen at the end of step 4, unless it
    /// declared that it handles back itself, which it then reads in its next declaration. A
    /// state's screen closes only with its state, so back leaves it open.
    pub fn back(&mut self) {
        let Some(open) = self.screens.holder() else {
            return;
        };
        let screen = &mut self.screens.registered[open.screen];
        if screen.handles_back || screen.listens {
            screen.inbox.back = true;
        } else if open.opened {
            let name = screen.name.clone();
            self.screens.requests.push(Request::Close(name));
        }
    }

    /// A press of an action that a screen reads itself, such as the dialogue screen's number
    /// keys: the screen holding input focus reads it in its next declaration through
    /// [`ScreenCx::presses`], unless it listens for the next pressed input.
    pub fn action(&mut self, action: ActionId) {
        let Some(open) = self.screens.holder() else {
            return;
        };
        let screen = &mut self.screens.registered[open.screen];
        if !screen.listens {
            screen.inbox.actions.push(action);
        }
    }

    /// Step 1's text input for the focused text field of the screen holding input focus:
    /// composed text, and the editing keys and clipboard shortcuts with their OS repeats,
    /// which repeat the edit (ENG-PLAT-015). A focus loss forgets the Ctrl keys held.
    pub fn field(&mut self, event: &PlatformEvent, clipboard: &mut dyn Clipboard) {
        let edit = match event {
            PlatformEvent::Text(text) => Edit::Insert(text.clone()),
            PlatformEvent::FocusLost => {
                self.screens.ctrl = [false; 2];
                return;
            }
            &PlatformEvent::Device(DeviceEvent::Key { scancode, down, .. }) => {
                let side = [Scancode::LEFT_CTRL, Scancode::RIGHT_CTRL]
                    .iter()
                    .position(|&k| k == scancode);
                if let Some(side) = side {
                    self.screens.ctrl[side] = down;
                    return;
                }
                let ctrl = self.screens.ctrl.contains(&true);
                match Edit::of_key(scancode, ctrl) {
                    Some(edit) if down => edit,
                    _ => return,
                }
            }
            _ => return,
        };
        if let Some(screen) = self.screens.widget_input_holder() {
            self.ui.edit(screen, edit, clipboard);
        }
    }

    /// A raw device event: the first input pressed reaches a listening screen (ENG-PLAT,
    /// Bindings). Every device event passes here, so joysticks can be named by GUID.
    pub fn device(&mut self, event: &DeviceEvent) {
        let screens = &mut *self.screens;
        match *event {
            DeviceEvent::JoystickConnected { joystick, guid } => {
                screens.joysticks.push((joystick, guid));
            }
            DeviceEvent::JoystickDisconnected { joystick } => {
                screens.joysticks.retain(|&(id, _)| id != joystick);
            }
            _ => {}
        }
        let Some(open) = screens.holder() else {
            return;
        };
        let joysticks = &screens.joysticks;
        let screen = &mut screens.registered[open.screen];
        if screen.listens && screen.inbox.pressed.is_none() {
            let guid = |id| joysticks.iter().find(|&&(j, _)| j == id).map(|&(_, g)| g);
            screen.inbox.pressed = Pressed::of(event, guid);
        }
    }
}

#[cfg(test)]
mod tests;
