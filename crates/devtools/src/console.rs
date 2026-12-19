//! The debug console: commands that engine and game crates register at startup, and the
//! built-ins `do` and `eval`, which reach the content language, and `view` and `views`, which
//! switch debug views (ENG-DIAG, Console commands). Changes to the world are queued as UI
//! commands and applied at the start of the next tick's pre-tick phase (ENG-LOOP, Pre-tick
//! queue).

use std::collections::BTreeMap;
use std::panic::Location;
use std::path::Path;
use std::sync::Arc;

use mudwright_content::{
    LogicRegistry, Names, RunValue, Scope, compile_condition, compile_effect, eval,
    parse_condition, parse_effect,
};
use mudwright_ecs::World;
use mudwright_world::effects::SharedLogic;
use mudwright_world::{UiCommand, WorldEnv, apply_ui, content_effects, queue_ui_commands};

use crate::DebugViews;

/// The file in the user data directory that holds the console's history, one line each.
pub const HISTORY_FILE: &str = "console-history.txt";
/// The history keeps at most this many lines, the latest.
pub const HISTORY_LIMIT: usize = 1000;
/// The entry name effects from the console carry, for the effect limits' messages.
pub const CONSOLE_ENTRY: &str = "console";
/// The built-in commands, whose names no registered command may take.
pub const BUILT_INS: [&str; 5] = ["do", "eval", "help", "view", "views"];

/// A console command parameter's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    /// A whole number.
    Int,
    /// A number.
    Float,
    /// `true` or `false`, or `on` or `off`.
    Bool,
    /// One word, such as a name.
    Word,
}

impl Param {
    fn name(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Float => "float",
            Self::Bool => "on|off",
            Self::Word => "word",
        }
    }

    fn parse(self, word: &str) -> Option<Arg> {
        match self {
            Self::Int => word.parse().ok().map(Arg::Int),
            Self::Float => word
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite())
                .map(Arg::Float),
            Self::Bool => match word {
                "true" | "on" => Some(Arg::Bool(true)),
                "false" | "off" => Some(Arg::Bool(false)),
                _ => None,
            },
            Self::Word => Some(Arg::Word(word.to_owned())),
        }
    }
}

/// A parsed argument of a console command.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    /// A whole number.
    Int(i64),
    /// A finite number.
    Float(f64),
    /// A switch.
    Bool(bool),
    /// One word.
    Word(String),
}

/// What a command runs with: the world, if there is one, to read and to queue UI commands
/// on, the debug views, and the lines it prints.
pub struct ConsoleCx<'a> {
    world: Option<&'a mut World>,
    views: &'a mut DebugViews,
    out: Vec<String>,
}

impl ConsoleCx<'_> {
    /// Prints a line in the console.
    pub fn print(&mut self, line: impl Into<String>) {
        self.out.push(line.into());
    }

    /// The world, to read.
    pub fn world(&self) -> Option<&World> {
        self.world.as_deref()
    }

    /// Queues a UI command that changes the world, applied at the start of the next tick's
    /// pre-tick phase; an error without a world.
    pub fn queue(&mut self, command: UiCommand) -> Result<(), String> {
        let world = self.world.as_deref_mut().ok_or_else(no_world)?;
        queue_ui_commands(world, [command]);
        Ok(())
    }

    /// The debug views.
    pub fn views(&mut self) -> &mut DebugViews {
        self.views
    }
}

fn no_world() -> String {
    "there is no world; nothing changed".to_owned()
}

/// A command's function: its parsed arguments and its context. `Err` prints the error; a
/// command that fails changes nothing.
pub type CommandFn = Box<dyn FnMut(&[Arg], &mut ConsoleCx<'_>) -> Result<(), String>>;

struct Command {
    params: Vec<Param>,
    help: String,
    at: &'static Location<'static>,
    run: CommandFn,
}

/// What `do` and `eval` compile against: the registered query functions and effect types,
/// and the active content's index. The facade sets it when content loads or reloads.
#[derive(Debug, Clone)]
pub struct ConsoleLogic {
    /// The registered query functions and effect types.
    pub logic: Arc<LogicRegistry>,
    /// The active content's entries, variables, and named conditions.
    pub names: Arc<Names>,
}

/// The debug console.
#[derive(Default)]
pub struct Console {
    commands: BTreeMap<String, Command>,
    logic: Option<ConsoleLogic>,
    history: Vec<String>,
}

impl Console {
    /// A console with only the built-ins.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a command: a name, typed parameters, a help line, and its function.
    ///
    /// # Panics
    ///
    /// On a built-in's name, and on a name registered before, naming both registrations.
    #[track_caller]
    pub fn register(
        &mut self,
        name: &str,
        params: Vec<Param>,
        help: &str,
        run: impl FnMut(&[Arg], &mut ConsoleCx<'_>) -> Result<(), String> + 'static,
    ) {
        let at = Location::caller();
        assert!(
            !BUILT_INS.contains(&name),
            "the console command `{name}` registered at {at} takes a built-in command's name"
        );
        assert!(
            !name.is_empty() && !name.contains(char::is_whitespace),
            "the console command name `{name}` registered at {at} is empty or holds a space"
        );
        if let Some(first) = self.commands.get(name) {
            panic!(
                "the console command `{name}` is registered twice: at {} and at {at}",
                first.at
            );
        }
        self.commands.insert(
            name.to_owned(),
            Command {
                params,
                help: help.to_owned(),
                at,
                run: Box::new(run),
            },
        );
    }

    /// Sets what `do` and `eval` compile against; `None` before content is loaded.
    pub fn set_logic(&mut self, logic: Option<ConsoleLogic>) {
        self.logic = logic;
    }

    /// The registered commands in name order, with their help lines.
    pub fn commands(&self) -> impl Iterator<Item = (&str, &str)> {
        self.commands
            .iter()
            .map(|(n, c)| (n.as_str(), c.help.as_str()))
    }

    /// The lines entered, oldest first.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Runs one line of input and returns what it printed. Input that fails to parse or
    /// names something unknown changes nothing and prints an error (ENG-DIAG-016).
    pub fn run(
        &mut self,
        line: &str,
        world: Option<&mut World>,
        views: &mut DebugViews,
    ) -> Vec<String> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        if self.history.last().map(String::as_str) != Some(line) {
            self.history.push(line.to_owned());
            let over = self.history.len().saturating_sub(HISTORY_LIMIT);
            self.history.drain(..over);
        }
        let mut cx = ConsoleCx {
            world,
            views,
            out: Vec::new(),
        };
        let (name, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(n, r)| (n, r.trim()));
        let result = match name {
            "do" => self.run_do(rest, &mut cx),
            "eval" => self.run_eval(rest, &mut cx),
            "help" => {
                self.help(&mut cx);
                Ok(())
            }
            "view" => view(rest, &mut cx),
            "views" => {
                list_views(&mut cx);
                Ok(())
            }
            _ => self.run_registered(name, rest, &mut cx),
        };
        if let Err(e) = result {
            cx.print(format!("error: {e}"));
        }
        cx.out
    }

    fn logic(&self) -> Result<&ConsoleLogic, String> {
        self.logic
            .as_ref()
            .ok_or_else(|| "no content is loaded; nothing changed".to_owned())
    }

    /// `do <effect>`: compiles the effect against the content and queues it as a UI command.
    fn run_do(&self, text: &str, cx: &mut ConsoleCx<'_>) -> Result<(), String> {
        let world = cx.world.as_deref_mut().ok_or_else(no_world)?;
        let logic = self.logic()?;
        let parsed = parse_effect(text).map_err(|e| at(text, e.at, &e.message))?;
        let compiled = compile_effect(&parsed, &logic.logic, &logic.names, &console_scope())
            .map_err(|e| at(text, e.at, &e.message))?;
        let fns = world
            .try_resource::<SharedLogic>()
            .map(|l| l.0.clone())
            .ok_or_else(|| "the world has no logic implementations; nothing changed".to_owned())?;
        let commands = content_effects(CONSOLE_ENTRY, &[compiled], &fns)
            .into_iter()
            .map(|effect| {
                UiCommand::new(&format!("console `do {text}`"), move |world| {
                    apply_ui(world, effect);
                    Ok(())
                })
            });
        queue_ui_commands(world, commands);
        cx.print(format!("queued for the next tick: {text}"));
        Ok(())
    }

    /// `eval <condition>`: evaluates a condition against the world now and prints its value.
    fn run_eval(&self, text: &str, cx: &mut ConsoleCx<'_>) -> Result<(), String> {
        let world = cx.world.as_deref().ok_or_else(no_world)?;
        let logic = self.logic()?;
        let parsed = parse_condition(text).map_err(|e| at(text, e.at, &e.message))?;
        let compiled = compile_condition(&parsed, &logic.logic, &logic.names, &console_scope())
            .map_err(|e| at(text, e.at, &e.message))?;
        let fns = world
            .try_resource::<SharedLogic>()
            .map(|l| l.0.clone())
            .unwrap_or_default();
        let value = eval(&compiled.tree, &WorldEnv::new(world, &fns));
        cx.print(show(&value));
        Ok(())
    }

    fn run_registered(
        &mut self,
        name: &str,
        rest: &str,
        cx: &mut ConsoleCx<'_>,
    ) -> Result<(), String> {
        let command = self
            .commands
            .get_mut(name)
            .ok_or_else(|| format!("unknown command `{name}`; `help` lists them"))?;
        let words: Vec<&str> = rest.split_whitespace().collect();
        if words.len() != command.params.len() {
            return Err(format!(
                "`{name}` takes {} arguments, not {}: {name}{}",
                command.params.len(),
                words.len(),
                usage(&command.params)
            ));
        }
        let mut args = Vec::with_capacity(words.len());
        for (i, (word, param)) in words.iter().zip(&command.params).enumerate() {
            let arg = param.parse(word).ok_or_else(|| {
                format!(
                    "argument {} of `{name}` is `{word}`, which isn't a {}",
                    i + 1,
                    param.name()
                )
            })?;
            args.push(arg);
        }
        (command.run)(&args, cx)
    }

    fn help(&self, cx: &mut ConsoleCx<'_>) {
        cx.print("do <effect>: applies an effect written as in content, at the next tick");
        cx.print("eval <condition>: prints a condition's value");
        cx.print("view <name> on|off: switches a debug view");
        cx.print("views: lists the debug views");
        for (name, c) in &self.commands {
            cx.print(format!("{name}{}: {}", usage(&c.params), c.help));
        }
    }

    /// Reads the history from its file in `user_data`; a missing file leaves it empty.
    pub fn restore_history(&mut self, user_data: &Path) {
        let path = user_data.join(HISTORY_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                self.history = text
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_owned)
                    .collect();
                let over = self.history.len().saturating_sub(HISTORY_LIMIT);
                self.history.drain(..over);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!(
                "the console history in {} can't be read: {e}",
                path.display()
            ),
        }
    }

    /// Writes the history to its file in `user_data`.
    pub fn store_history(&self, user_data: &Path) -> std::io::Result<()> {
        let mut text = String::new();
        for line in &self.history {
            text.push_str(line);
            text.push('\n');
        }
        std::fs::create_dir_all(user_data)?;
        std::fs::write(user_data.join(HISTORY_FILE), text)
    }
}

/// The console's logic belongs to no entry: it names variables by full name, has the player
/// as its subject through `player`, and binds no conversation's names (ENG-DIAG, Console
/// commands).
fn console_scope() -> Scope {
    Scope::default()
}

/// An error at a byte offset of the text, as a column.
fn at(text: &str, offset: usize, message: &str) -> String {
    let column = text.get(..offset).map_or(offset, |t| t.chars().count()) + 1;
    format!("at column {column} of `{text}`: {message}; nothing changed")
}

fn usage(params: &[Param]) -> String {
    params.iter().map(|p| format!(" <{}>", p.name())).collect()
}

/// A value as the console prints it.
fn show(value: &RunValue) -> String {
    match value {
        RunValue::Bool(b) => b.to_string(),
        RunValue::Int(i) => i.to_string(),
        RunValue::Float(f) => f.to_string(),
        RunValue::Asset(a) => format!("asset `{a}`"),
        RunValue::Entry(k, id) => format!("{k} `{id}`"),
        RunValue::SubEntry(k, id, sub) => format!("{k} `{id}.{sub}`"),
        RunValue::Entity(e) => format!("entity {e:#x}"),
        RunValue::Collection(items) => {
            let items: Vec<String> = items.iter().map(show).collect();
            format!("[{}]", items.join(", "))
        }
    }
}

/// `view <name> on|off`.
fn view(rest: &str, cx: &mut ConsoleCx<'_>) -> Result<(), String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let [name, switch] = words.as_slice() else {
        return Err("usage: view <name> on|off".to_owned());
    };
    let Some(Arg::Bool(on)) = Param::Bool.parse(switch) else {
        return Err(format!("`{switch}` isn't on or off"));
    };
    cx.views.set(name, on)?;
    cx.print(format!("{name} is {}", if on { "on" } else { "off" }));
    Ok(())
}

fn list_views(cx: &mut ConsoleCx<'_>) {
    let lines: Vec<String> = cx
        .views
        .list()
        .map(|(name, help, on)| format!("{name} [{}]: {help}", if on { "on" } else { "off" }))
        .collect();
    if lines.is_empty() {
        cx.print("no debug views are registered");
    }
    cx.out.extend(lines);
}

#[cfg(test)]
mod tests;
