//! A development build's tools (ENG-DIAG, Debug views and the debug console): the debug
//! console and the debug views, run against the world session and the runner. Only the
//! facade's `devtools` feature compiles this module, so a release build registers no console
//! command, debug view, or console action (ENG-DIAG-013).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{ContentStore, KindRegistry, LogicRegistry, Names};
use mudwright_core::LogSink;
use mudwright_devtools::{
    Console, ConsoleLogic, DebugViews, ErrorBadge, bind_console_default, egui,
    register_console_action,
};
use mudwright_ecs::World;
use mudwright_platform::{ActionId, ActionRegistry, Bindings};

use crate::runner::{DebugRequest, Runner};
use crate::session::Session;

/// The tick-debugging commands the engine registers (ENG-LOOP, Tick debugging).
pub const TICK_COMMANDS: [(&str, DebugRequest, &str); 3] = [
    ("freeze", DebugRequest::Freeze, "freezes the simulation"),
    (
        "unfreeze",
        DebugRequest::Unfreeze,
        "lets the simulation run again",
    ),
    ("step", DebugRequest::Step, "runs one tick while frozen"),
];

/// The debug console and the debug views. Engine and game crates register their commands
/// on `console` and their views on `views` at startup.
pub struct DevTools {
    /// The console, with the engine's commands.
    pub console: Console,
    /// The debug views.
    pub views: DebugViews,
    /// The engine-defined action that opens the console.
    pub action: ActionId,
    /// The badge counting errors and warnings, with its log panel.
    pub badge: ErrorBadge,
    /// Tick-debugging requests the console's commands made, for the runner.
    requests: Rc<RefCell<Vec<DebugRequest>>>,
}

impl DevTools {
    /// Registers the console's action in the engine's action set, and the engine's console
    /// commands.
    pub fn register(registry: &mut ActionRegistry) -> Self {
        let action = register_console_action(registry);
        let requests = Rc::new(RefCell::new(Vec::new()));
        let mut console = Console::new();
        for (name, request, help) in TICK_COMMANDS {
            let queue = requests.clone();
            console.register(name, Vec::new(), help, move |_, cx| {
                queue.borrow_mut().push(request);
                cx.print(format!("{name}: at the next frame"));
                Ok(())
            });
        }
        Self {
            console,
            views: DebugViews::new(),
            action,
            badge: ErrorBadge::new(),
            requests,
        }
    }

    /// Gives the console's action its default key unless it is bound.
    pub fn bind_defaults(&self, bindings: &mut Bindings) {
        bind_console_default(self.action, bindings);
    }

    /// Sets what `do` and `eval` compile against: the registered logic and the active
    /// content's entries and variables. Called at Boot and after each reload batch.
    pub fn set_content(
        &mut self,
        store: Option<&ContentStore>,
        kinds: &KindRegistry,
        logic: Arc<LogicRegistry>,
    ) {
        let logic = store.map(|store| ConsoleLogic {
            logic,
            names: Arc::new(names_of(store, kinds)),
        });
        self.console.set_logic(logic);
    }

    /// Runs one line of console input against the session's world, if one is loaded, and
    /// hands the runner the freeze, unfreeze, and step it asked for. Returns what it printed.
    pub fn run(
        &mut self,
        line: &str,
        session: Option<&mut Session>,
        runner: &mut Runner,
    ) -> Vec<String> {
        let world = session.and_then(world_of);
        let out = self.console.run(line, world, &mut self.views);
        for request in self.requests.borrow_mut().drain(..) {
            runner.debug(request);
        }
        out
    }

    /// Draws the error badge with the sink's counts since start, and its log panel with the
    /// sink's recent lines while it is open (ENG-DIAG, Errors while playing).
    pub fn badge_ui(&mut self, ctx: &egui::Context, sink: &LogSink) {
        self.badge.ui(ctx, sink.counts(), || sink.ring_lines());
    }

    /// Reads the console's history and the views that are on from the user data directory.
    pub fn restore(&mut self, user_data: &Path) {
        self.console.restore_history(user_data);
        self.views.restore(user_data);
    }

    /// Writes the console's history and the views that are on to the user data directory.
    pub fn store(&self, user_data: &Path) {
        if let Err(e) = self.console.store_history(user_data) {
            log::warn!("the console history can't be written: {e}");
        }
        if let Err(e) = self.views.store(user_data) {
            log::warn!("the debug views that are on can't be written: {e}");
        }
    }
}

/// The session's world while one is loaded.
fn world_of(session: &mut Session) -> Option<&mut World> {
    session.regions()?;
    Some(&mut session.world)
}

/// The active content's index: every entry and its variables, as validation builds it.
fn names_of(store: &ContentStore, kinds: &KindRegistry) -> Names {
    let mut names = Names::default();
    for checked in store.entries() {
        names.add_entry(&checked.entry, kinds);
        for var in &checked.vars {
            names.vars.insert(var.full_name.clone(), var.ty.clone());
        }
    }
    names
}
