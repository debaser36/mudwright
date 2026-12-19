//! Debug views: switchable development displays that crates register at startup by dotted
//! name, and the set that is on, kept across runs (ENG-DIAG, Debug views).

use std::collections::{BTreeMap, BTreeSet};
use std::panic::Location;
use std::path::Path;

/// The file in the user data directory that holds the views that are on, one name per line.
pub const VIEWS_FILE: &str = "debug-views.txt";

struct View {
    help: String,
    at: &'static Location<'static>,
}

/// The registered debug views and which of them are on.
#[derive(Default)]
pub struct DebugViews {
    views: BTreeMap<String, View>,
    on: BTreeSet<String>,
}

/// Whether a view name is dotted: lowercase words of letters, digits, and underscores,
/// joined by dots, at least two of them.
fn dotted(name: &str) -> bool {
    let words: Vec<&str> = name.split('.').collect();
    words.len() >= 2
        && words.iter().all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

impl DebugViews {
    /// No views.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a view, off, with a dotted name such as `physics.navmesh` and a help line.
    ///
    /// # Panics
    ///
    /// On a name that isn't dotted, and on a name registered before, naming both
    /// registrations.
    #[track_caller]
    pub fn register(&mut self, name: &str, help: &str) {
        let at = Location::caller();
        assert!(
            dotted(name),
            "the debug view name `{name}` registered at {at} isn't a dotted name such as `physics.navmesh`"
        );
        if let Some(first) = self.views.get(name) {
            panic!(
                "the debug view `{name}` is registered twice: at {} and at {at}",
                first.at
            );
        }
        self.views.insert(
            name.to_owned(),
            View {
                help: help.to_owned(),
                at,
            },
        );
    }

    /// Switches a view on or off; an unknown name changes nothing and is an error naming it.
    pub fn set(&mut self, name: &str, on: bool) -> Result<(), String> {
        if !self.views.contains_key(name) {
            return Err(format!("unknown debug view `{name}`; `views` lists them"));
        }
        if on {
            self.on.insert(name.to_owned());
        } else {
            self.on.remove(name);
        }
        Ok(())
    }

    /// Whether a view is on: its crate draws it while it is.
    pub fn is_on(&self, name: &str) -> bool {
        self.on.contains(name)
    }

    /// Whether a view is registered.
    pub fn contains(&self, name: &str) -> bool {
        self.views.contains_key(name)
    }

    /// The registered views in name order: name, help line, and whether it is on.
    pub fn list(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.views
            .iter()
            .map(|(n, v)| (n.as_str(), v.help.as_str(), self.on.contains(n)))
    }

    /// The number of registered views.
    pub fn len(&self) -> usize {
        self.views.len()
    }

    /// Whether no view is registered.
    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    /// Switches on the views the file in `user_data` lists, after registration at startup. A
    /// missing file switches none on; a name no crate registered is skipped.
    pub fn restore(&mut self, user_data: &Path) {
        let path = user_data.join(VIEWS_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                log::warn!("the debug views in {} can't be read: {e}", path.display());
                return;
            }
        };
        for name in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if self.set(name, true).is_err() {
                log::info!("the debug view `{name}` that was on is no longer registered");
            }
        }
    }

    /// Writes the views that are on to the file in `user_data`.
    pub fn store(&self, user_data: &Path) -> std::io::Result<()> {
        let mut text = String::new();
        for name in &self.on {
            text.push_str(name);
            text.push('\n');
        }
        std::fs::create_dir_all(user_data)?;
        std::fs::write(user_data.join(VIEWS_FILE), text)
    }
}
