//! Player settings (ENG-UI, Settings mechanism): the registry that engine crates and the game
//! add their settings to, applying a changed value at once, the confirmation a risky change
//! waits for, and `settings.toml` in the user data directory. The registry is generic over
//! the context its apply functions change, which the facade chooses.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::time::Duration;

use mudwright_platform::{ReplaceStep, replace_file};
use toml::{Table, Value};

/// The settings file's name in the user data directory.
pub const SETTINGS_FILE: &str = "settings.toml";

/// The settings file's table of binding overrides; no setting is named under it.
pub const BINDINGS_TABLE: &str = "bindings";

/// How long a risky change waits for confirmation before it reverts, in real frame time.
pub const CONFIRM_TIME: Duration = Duration::from_secs(15);

/// A setting's type, which decides the widget that shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingType {
    /// On or off.
    Toggle,
    /// A whole number from `min` to `max` in steps of `step`.
    Whole { min: i64, max: i64, step: i64 },
    /// A decimal number from `min` to `max` in steps of `step`.
    Decimal { min: f64, max: f64, step: f64 },
    /// One of a list of names.
    Choice(Vec<String>),
}

/// A setting's value.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    /// A toggle's value.
    Toggle(bool),
    /// A whole number.
    Whole(i64),
    /// A decimal number.
    Decimal(f64),
    /// The name of a choice.
    Choice(String),
}

impl fmt::Display for SettingValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", toml_value(self))
    }
}

impl SettingType {
    /// The value as this type stores it, snapped to the step, or `None` if it is of another
    /// type or outside the range or the list.
    pub fn accept(&self, value: &SettingValue) -> Option<SettingValue> {
        match (self, value) {
            (Self::Toggle, SettingValue::Toggle(_)) => Some(value.clone()),
            (&Self::Whole { min, max, step }, &SettingValue::Whole(v)) => {
                if v < min || v > max {
                    return None;
                }
                let (min, max, step) = (i128::from(min), i128::from(max), i128::from(step));
                let snapped = min + (i128::from(v) - min + step / 2) / step * step;
                let snapped = if snapped > max {
                    snapped - step
                } else {
                    snapped
                };
                i64::try_from(snapped).ok().map(SettingValue::Whole)
            }
            (&Self::Decimal { min, max, step }, &SettingValue::Decimal(v)) => {
                let slack = step * 1e-6;
                if !v.is_finite() || v < min - slack || v > max + slack {
                    return None;
                }
                let snapped = min + ((v - min) / step).round() * step;
                Some(SettingValue::Decimal(snapped.clamp(min, max)))
            }
            (Self::Choice(names), SettingValue::Choice(v)) => {
                names.contains(v).then(|| value.clone())
            }
            _ => None,
        }
    }

    /// A slider's position for `value`: its step from the minimum and the number of steps in
    /// the range. `None` for a toggle, a choice, or a value of another type.
    pub fn position(&self, value: &SettingValue) -> Option<(u32, u32)> {
        let (at, steps) = match (self, value) {
            (&Self::Whole { min, max, step }, &SettingValue::Whole(v)) => {
                let (min, step) = (i128::from(min), i128::from(step));
                let steps = (i128::from(max) - min) / step;
                ((i128::from(v) - min) / step, steps)
            }
            (&Self::Decimal { min, max, step }, &SettingValue::Decimal(v)) => {
                let steps = ((max - min) / step + 1e-6).floor();
                let at = ((v - min) / step).round();
                (at as i128, steps as i128)
            }
            _ => return None,
        };
        let steps = u32::try_from(steps).ok()?;
        Some((u32::try_from(at.max(0)).ok()?.min(steps), steps))
    }

    /// The value `n` steps on from `value`: a number stays in its range, a choice wraps around
    /// its list, and a toggle flips on an odd `n`. `None` for a value of another type.
    pub fn stepped(&self, value: &SettingValue, n: i32) -> Option<SettingValue> {
        match (self, value) {
            (Self::Toggle, &SettingValue::Toggle(on)) => {
                Some(SettingValue::Toggle(on ^ (n % 2 != 0)))
            }
            (&Self::Whole { min, max, step }, &SettingValue::Whole(v)) => {
                let moved = i128::from(v) + i128::from(n) * i128::from(step);
                let moved = moved.clamp(i128::from(min), i128::from(max));
                self.accept(&SettingValue::Whole(i64::try_from(moved).ok()?))
            }
            (&Self::Decimal { min, max, step }, &SettingValue::Decimal(v)) => {
                let moved = (v + f64::from(n) * step).clamp(min, max);
                self.accept(&SettingValue::Decimal(moved))
            }
            (Self::Choice(names), SettingValue::Choice(v)) => {
                let i = names.iter().position(|name| name == v)?;
                let len = i64::try_from(names.len()).ok()?;
                let j = (i64::try_from(i).ok()? + i64::from(n)).rem_euclid(len);
                names
                    .get(usize::try_from(j).ok()?)
                    .cloned()
                    .map(SettingValue::Choice)
            }
            _ => None,
        }
    }

    fn is_valid(&self) -> bool {
        match self {
            Self::Toggle => true,
            &Self::Whole { min, max, step } => min <= max && step > 0,
            &Self::Decimal { min, max, step } => {
                min.is_finite() && max.is_finite() && min <= max && step.is_finite() && step > 0.0
            }
            Self::Choice(names) => {
                !names.is_empty()
                    && names
                        .iter()
                        .enumerate()
                        .all(|(i, n)| !n.is_empty() && !names[..i].contains(n))
            }
        }
    }
}

/// What a setting is: its name, type, default, and where the settings screen shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingDef {
    /// The name, namespaced by its owner, such as `audio.volume.music`.
    pub name: String,
    /// The type.
    pub ty: SettingType,
    /// The value it has until the player changes it.
    pub default: SettingValue,
    /// The settings screen page it shows on; by default its owner, the name's first part.
    pub category: String,
    /// The text key of its label; by default its name.
    pub label: String,
    /// Whether a change waits for confirmation and reverts without it.
    pub risky: bool,
    /// The text a choice shows when it isn't a message, such as a language's name in itself
    /// (ENG-LOC-001), by choice; any other choice shows its text key.
    pub shown: Vec<(String, String)>,
}

impl SettingDef {
    /// A setting of any type.
    pub fn new(name: &str, ty: SettingType, default: SettingValue) -> Self {
        Self {
            name: name.to_owned(),
            ty,
            default,
            category: name.split('.').next().unwrap_or_default().to_owned(),
            label: name.to_owned(),
            risky: false,
            shown: Vec::new(),
        }
    }

    /// A toggle.
    pub fn toggle(name: &str, default: bool) -> Self {
        Self::new(name, SettingType::Toggle, SettingValue::Toggle(default))
    }

    /// A whole number in a range.
    pub fn whole(name: &str, min: i64, max: i64, step: i64, default: i64) -> Self {
        let ty = SettingType::Whole { min, max, step };
        Self::new(name, ty, SettingValue::Whole(default))
    }

    /// A decimal number in a range.
    pub fn decimal(name: &str, min: f64, max: f64, step: f64, default: f64) -> Self {
        let ty = SettingType::Decimal { min, max, step };
        Self::new(name, ty, SettingValue::Decimal(default))
    }

    /// A choice from a list of names.
    pub fn choice(name: &str, names: &[&str], default: &str) -> Self {
        let ty = SettingType::Choice(names.iter().map(|&n| n.to_owned()).collect());
        Self::new(name, ty, SettingValue::Choice(default.to_owned()))
    }

    /// The same setting on another page of the settings screen.
    pub fn category(mut self, category: &str) -> Self {
        category.clone_into(&mut self.category);
        self
    }

    /// The same setting with another label text key.
    pub fn label(mut self, key: &str) -> Self {
        key.clone_into(&mut self.label);
        self
    }

    /// The same setting, risky.
    pub fn risky(mut self) -> Self {
        self.risky = true;
        self
    }

    /// The same setting, with choices that show these texts, as (choice, text) pairs,
    /// instead of their text keys.
    pub fn shown_as(mut self, shown: Vec<(String, String)>) -> Self {
        self.shown = shown;
        self
    }
}

/// A failed registration or change.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsError {
    /// The name isn't two or more dot-separated parts of lowercase letters, digits, and
    /// underscores, or it lies under the bindings table.
    BadName(String),
    /// A setting is already registered under the name.
    Taken(String),
    /// The name and another setting's name are one inside the other, which the file can't
    /// store both of.
    Clash { name: String, with: String },
    /// The type has an empty range, a step that isn't positive, or no or repeated choices.
    BadType(String),
    /// The default isn't a value of the type, or has no category.
    BadDefault(String),
    /// No setting is registered under the name.
    Unknown(String),
    /// The value isn't one of the setting's values.
    Invalid { name: String, value: SettingValue },
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadName(n) => write!(
                f,
                "setting name `{n}` must be namespaced by its owner, such as `audio.volume.music`"
            ),
            Self::Taken(n) => write!(f, "setting `{n}` is registered twice"),
            Self::Clash { name, with } => {
                write!(f, "setting `{name}` clashes with setting `{with}`")
            }
            Self::BadType(n) => write!(f, "setting `{n}` has an invalid type"),
            Self::BadDefault(n) => write!(f, "setting `{n}` has an invalid default or category"),
            Self::Unknown(n) => write!(f, "no setting is registered under `{n}`"),
            Self::Invalid { name, value } => {
                write!(f, "`{value}` is not a value of setting `{name}`")
            }
        }
    }
}

impl std::error::Error for SettingsError {}

/// A warning from loading the settings file; the settings concerned take their defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsWarning {
    /// The file can't be read or isn't TOML.
    Unreadable { file: String, reason: String },
    /// The file names a setting no one registered.
    Unknown(String),
    /// The file's value isn't one of the setting's values.
    Invalid { name: String, value: String },
}

impl fmt::Display for SettingsWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { file, reason } => write!(
                f,
                "settings file `{file}` can't be read, so every setting takes its default: {reason}"
            ),
            Self::Unknown(n) => write!(
                f,
                "setting `{n}` in the settings file dropped: no setting is registered under it"
            ),
            Self::Invalid { name, value } => write!(
                f,
                "setting `{name}` in the settings file dropped: `{value}` is not one of its values, \
                 so it takes its default"
            ),
        }
    }
}

/// A change of the settings that a screen asks for while it declares its widgets, which the
/// facade carries out with [`Settings::request`] at the end of step 4.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingRequest {
    /// Change a setting and apply the new value.
    Set { name: String, value: SettingValue },
    /// Keep the risky change waiting for confirmation.
    Confirm,
    /// Revert the risky change waiting for confirmation.
    Revert,
}

/// What screens read of the player settings while they declare their widgets.
pub trait SettingsView {
    /// Every setting with its current value, in registration order.
    fn all(&self) -> Vec<(&SettingDef, &SettingValue)>;

    /// The current value of a setting.
    fn value(&self, name: &str) -> Option<&SettingValue>;

    /// The risky change waiting for confirmation, if any.
    fn pending(&self) -> Option<Confirmation<'_>>;
}

impl<C: ?Sized> SettingsView for Settings<C> {
    fn all(&self) -> Vec<(&SettingDef, &SettingValue)> {
        self.entries.iter().map(|e| (&e.def, &e.value)).collect()
    }

    fn value(&self, name: &str) -> Option<&SettingValue> {
        self.get(name)
    }

    fn pending(&self) -> Option<Confirmation<'_>> {
        self.confirmation()
    }
}

/// What a change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The setting already had the value; nothing was applied.
    Unchanged,
    /// The value was applied.
    Applied,
    /// The value of a risky setting was applied and waits for confirmation.
    AwaitsConfirmation,
}

/// A risky change waiting for confirmation, for the screen that shows its countdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Confirmation<'a> {
    /// The setting's name.
    pub name: &'a str,
    /// The time until it reverts.
    pub left: Duration,
}

type Apply<C> = Box<dyn FnMut(&mut C, &SettingValue)>;

struct Entry<C: ?Sized> {
    def: SettingDef,
    value: SettingValue,
    apply: Apply<C>,
}

impl<C: ?Sized> Entry<C> {
    fn apply(&mut self, cx: &mut C) {
        (self.apply)(cx, &self.value);
    }
}

#[derive(Debug, Clone)]
struct Pending {
    index: usize,
    previous: SettingValue,
    waited: Duration,
}

/// The player settings: what is registered, the current values, and a risky change waiting
/// for confirmation. `C` is what apply functions change.
pub struct Settings<C: ?Sized> {
    entries: Vec<Entry<C>>,
    index: HashMap<String, usize>,
    pending: Option<Pending>,
    bindings: Option<Table>,
}

impl<C: ?Sized> Default for Settings<C> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
            pending: None,
            bindings: None,
        }
    }
}

impl<C: ?Sized> Settings<C> {
    /// No settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a setting with the function that applies a new value. Its value is the
    /// default until [`Self::load`] or a change.
    pub fn register(
        &mut self,
        def: SettingDef,
        apply: impl FnMut(&mut C, &SettingValue) + 'static,
    ) -> Result<(), SettingsError> {
        let name = def.name.clone();
        if !valid_name(&name) {
            return Err(SettingsError::BadName(name));
        }
        if self.index.contains_key(&name) {
            return Err(SettingsError::Taken(name));
        }
        let mut names = self.entries.iter().map(|e| &e.def.name);
        if let Some(other) = names.find(|o| nested(o, &name) || nested(&name, o)) {
            let with = other.clone();
            return Err(SettingsError::Clash { name, with });
        }
        if !def.ty.is_valid() {
            return Err(SettingsError::BadType(name));
        }
        let Some(value) = def
            .ty
            .accept(&def.default)
            .filter(|_| !def.category.is_empty())
        else {
            return Err(SettingsError::BadDefault(name));
        };
        self.index.insert(name, self.entries.len());
        self.entries.push(Entry {
            def,
            value,
            apply: Box::new(apply),
        });
        Ok(())
    }

    /// The current value of a setting.
    pub fn get(&self, name: &str) -> Option<&SettingValue> {
        self.index.get(name).map(|&i| &self.entries[i].value)
    }

    /// What a setting is.
    pub fn def(&self, name: &str) -> Option<&SettingDef> {
        self.index.get(name).map(|&i| &self.entries[i].def)
    }

    /// Every setting, in registration order.
    pub fn defs(&self) -> impl Iterator<Item = &SettingDef> {
        self.entries.iter().map(|e| &e.def)
    }

    /// The categories, in the order their first settings were registered.
    pub fn categories(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for e in &self.entries {
            if !out.contains(&e.def.category.as_str()) {
                out.push(&e.def.category);
            }
        }
        out
    }

    /// Changes a setting and applies the new value at once. A risky setting then waits for
    /// [`Self::confirm`]; changing it again restarts the wait and keeps the value to revert
    /// to, and changing another setting first reverts it.
    pub fn set(
        &mut self,
        cx: &mut C,
        name: &str,
        value: SettingValue,
    ) -> Result<Change, SettingsError> {
        let &i = self
            .index
            .get(name)
            .ok_or_else(|| SettingsError::Unknown(name.to_owned()))?;
        let Some(value) = self.entries[i].def.ty.accept(&value) else {
            let name = name.to_owned();
            return Err(SettingsError::Invalid { name, value });
        };
        if self.entries[i].value == value {
            return Ok(Change::Unchanged);
        }
        if self.pending.as_ref().is_some_and(|p| p.index != i) {
            self.revert(cx);
        }
        let entry = &mut self.entries[i];
        let previous = std::mem::replace(&mut entry.value, value);
        entry.apply(cx);
        if !entry.def.risky {
            return Ok(Change::Applied);
        }
        let previous = self.pending.take().map_or(previous, |p| p.previous);
        if previous == self.entries[i].value {
            return Ok(Change::Applied);
        }
        self.pending = Some(Pending {
            index: i,
            previous,
            waited: Duration::ZERO,
        });
        Ok(Change::AwaitsConfirmation)
    }

    /// The risky change waiting for confirmation, if any.
    pub fn confirmation(&self) -> Option<Confirmation<'_>> {
        self.pending.as_ref().map(|p| Confirmation {
            name: &self.entries[p.index].def.name,
            left: CONFIRM_TIME.saturating_sub(p.waited),
        })
    }

    /// Keeps the risky change waiting for confirmation.
    pub fn confirm(&mut self) {
        self.pending = None;
    }

    /// Reverts the risky change waiting for confirmation, if any, and applies the previous
    /// value. Returns whether there was one.
    pub fn revert(&mut self, cx: &mut C) -> bool {
        let Some(p) = self.pending.take() else {
            return false;
        };
        let entry = &mut self.entries[p.index];
        entry.value = p.previous;
        entry.apply(cx);
        true
    }

    /// Runs the confirmation's countdown on `elapsed` real frame time, and reverts the change
    /// once [`CONFIRM_TIME`] has passed. Returns whether it reverted.
    pub fn advance(&mut self, cx: &mut C, elapsed: Duration) -> bool {
        let Some(p) = &mut self.pending else {
            return false;
        };
        p.waited += elapsed;
        p.waited >= CONFIRM_TIME && self.revert(cx)
    }

    /// Carries out a screen's request. A change the registry refuses is logged as an error: the
    /// screen asked for a setting or value that isn't registered.
    pub fn request(&mut self, cx: &mut C, request: SettingRequest) {
        match request {
            SettingRequest::Set { name, value } => {
                if let Err(e) = self.set(cx, &name, value) {
                    log::error!("{e}");
                }
            }
            SettingRequest::Confirm => self.confirm(),
            SettingRequest::Revert => {
                self.revert(cx);
            }
        }
    }

    /// Loads the settings file at `path` and applies every setting once. A setting the file
    /// doesn't name, or names with an invalid value, takes its default; a missing file gives
    /// every default without a warning. Each warning is also logged.
    pub fn load(&mut self, cx: &mut C, path: &Path) -> Vec<SettingsWarning> {
        let file = path.display().to_string();
        let table = match std::fs::read_to_string(path) {
            Ok(text) => text.parse::<Table>().map_err(|e| e.to_string()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Table::new()),
            Err(e) => Err(e.to_string()),
        };
        let mut warnings = Vec::new();
        let mut found = vec![None; self.entries.len()];
        self.pending = None;
        self.bindings = None;
        match table {
            Ok(table) => self.read(&table, "", &mut found, &mut warnings),
            Err(reason) => warnings.push(SettingsWarning::Unreadable { file, reason }),
        }
        for (entry, value) in self.entries.iter_mut().zip(found) {
            entry.value = value.unwrap_or_else(|| entry.def.default.clone());
            entry.apply(cx);
        }
        for w in &warnings {
            log::warn!("{w}");
        }
        warnings
    }

    fn read(
        &mut self,
        table: &Table,
        prefix: &str,
        found: &mut [Option<SettingValue>],
        warnings: &mut Vec<SettingsWarning>,
    ) {
        for (key, value) in table {
            if prefix.is_empty() && key == BINDINGS_TABLE {
                self.bindings = value.as_table().cloned();
                continue;
            }
            let name = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            if let Some(&i) = self.index.get(&name) {
                match from_toml(&self.entries[i].def.ty, value) {
                    Some(v) => found[i] = Some(v),
                    None => warnings.push(SettingsWarning::Invalid {
                        name,
                        value: value.to_string(),
                    }),
                }
            } else if let Some(t) = value.as_table().filter(|_| self.holds_under(&name)) {
                self.read(t, &name, found, warnings);
            } else {
                warnings.push(SettingsWarning::Unknown(name));
            }
        }
    }

    fn holds_under(&self, prefix: &str) -> bool {
        self.index.keys().any(|n| nested(prefix, n))
    }

    /// The binding overrides table as loaded from the settings file or last set, `None`
    /// without one.
    pub fn bindings(&self) -> Option<&Table> {
        self.bindings.as_ref()
    }

    /// Replaces the binding overrides table the settings file is written with, `None` to
    /// write none.
    pub fn set_bindings(&mut self, table: Option<Table>) {
        self.bindings = table;
    }

    /// The settings file's text: every setting's value, a risky change waiting for
    /// confirmation as its previous value, and the binding overrides table as loaded.
    pub fn to_toml(&self) -> String {
        let mut root = Table::new();
        for (i, e) in self.entries.iter().enumerate() {
            let value = match &self.pending {
                Some(p) if p.index == i => &p.previous,
                _ => &e.value,
            };
            insert(&mut root, &e.def.name, toml_value(value));
        }
        if let Some(b) = &self.bindings {
            root.insert(BINDINGS_TABLE.to_owned(), Value::Table(b.clone()));
        }
        root.to_string()
    }

    /// Reverts a risky change waiting for confirmation, then replaces the settings file at
    /// `path` atomically (ENG-UI-030), reporting each step of the replace to `observe`.
    pub fn store(
        &mut self,
        cx: &mut C,
        path: &Path,
        observe: &mut dyn FnMut(ReplaceStep),
    ) -> io::Result<()> {
        self.revert(cx);
        replace_file(path, self.to_toml().as_bytes(), observe, None)
    }
}

/// Two or more dot-separated parts of lowercase ASCII letters, digits, and underscores, the
/// first not the bindings table.
fn valid_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() >= 2
        && parts[0] != BINDINGS_TABLE
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
}

/// Whether `inner` lies under `outer`, as `a.b.c` under `a.b`.
fn nested(outer: &str, inner: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.starts_with('.'))
}

fn from_toml(ty: &SettingType, value: &Value) -> Option<SettingValue> {
    let value = match (ty, value) {
        (SettingType::Toggle, &Value::Boolean(b)) => SettingValue::Toggle(b),
        (SettingType::Whole { .. }, &Value::Integer(n)) => SettingValue::Whole(n),
        (SettingType::Decimal { .. }, &Value::Float(x)) => SettingValue::Decimal(x),
        #[expect(
            clippy::cast_precision_loss,
            reason = "a whole number written for a decimal"
        )]
        (SettingType::Decimal { .. }, &Value::Integer(n)) => SettingValue::Decimal(n as f64),
        (SettingType::Choice(_), Value::String(s)) => SettingValue::Choice(s.clone()),
        _ => return None,
    };
    ty.accept(&value)
}

fn toml_value(value: &SettingValue) -> Value {
    match value {
        &SettingValue::Toggle(b) => Value::Boolean(b),
        &SettingValue::Whole(n) => Value::Integer(n),
        &SettingValue::Decimal(x) => Value::Float(x),
        SettingValue::Choice(s) => Value::String(s.clone()),
    }
}

/// Inserts `value` at the dotted `name`, creating the tables on the way. Registration keeps
/// names from clashing, so every part on the way is a table.
fn insert(root: &mut Table, name: &str, value: Value) {
    let mut table = root;
    let mut parts = name.split('.').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            table.insert(part.to_owned(), value);
            return;
        }
        let next = table
            .entry(part.to_owned())
            .or_insert_with(|| Value::Table(Table::new()));
        let Value::Table(t) = next else {
            return;
        };
        table = t;
    }
}

#[cfg(test)]
mod tests;
