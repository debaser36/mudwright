//! What every crate's errors share: the content location and the fatal marker (ENG-CORE,
//! Errors). Each crate defines its own error enum; nothing here is a catch-all error type.

use std::fmt;

/// Where in a file a content error is: a line and column, or a key path for formats
/// addressed by keys.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Position {
    /// A 1-based line and column.
    LineColumn {
        /// The 1-based line.
        line: u32,
        /// The 1-based column.
        column: u32,
    },
    /// A key path, such as `items.sword.damage`.
    KeyPath(String),
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Position::LineColumn { line, column } => write!(f, "line {line}, column {column}"),
            Position::KeyPath(path) => write!(f, "key `{path}`"),
        }
    }
}

/// Where a content or asset error comes from (glossary: content location). The file,
/// position, and entry are required by [`ContentLocation::new`]; the mod is optional
/// (ENG-CORE-064). Its `Display` names every field it holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentLocation {
    file: String,
    position: Position,
    entry: String,
    mod_id: Option<String>,
}

impl ContentLocation {
    /// A location in base content: this file, position within it, and entry.
    pub fn new(file: impl Into<String>, position: Position, entry: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            position,
            entry: entry.into(),
            mod_id: None,
        }
    }

    /// The same location in content from the mod with this mod ID.
    pub fn in_mod(mut self, mod_id: impl Into<String>) -> Self {
        self.mod_id = Some(mod_id.into());
        self
    }

    /// The file.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// The position within the file.
    pub fn position(&self) -> &Position {
        &self.position
    }

    /// The entry.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The mod ID, for mod content.
    pub fn mod_id(&self) -> Option<&str> {
        self.mod_id.as_deref()
    }
}

impl fmt::Display for ContentLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, {}, entry `{}`",
            self.file, self.position, self.entry
        )?;
        if let Some(mod_id) = &self.mod_id {
            write!(f, ", mod `{mod_id}`")?;
        }
        Ok(())
    }
}

/// Whether an error is recoverable or a fatal environment error (ENG-ARCH, Error handling
/// and panics). The facade reports a recoverable error and exits cleanly on a fatal one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    /// The engine reports the error and carries on.
    Recoverable,
    /// A fatal environment error: the engine exits cleanly.
    Fatal,
}

/// The fatal marker: implemented by every crate's error enum, so the facade can tell fatal
/// environment errors from recoverable ones without knowing the crate's error type.
pub trait Classify {
    /// This error's severity.
    fn severity(&self) -> Severity;

    /// Whether this is a fatal environment error.
    fn is_fatal(&self) -> bool {
        self.severity() == Severity::Fatal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-CORE-064
    #[test]
    fn a_location_without_a_mod_names_file_position_and_entry() {
        let loc = ContentLocation::new(
            "content/items.ron",
            Position::LineColumn {
                line: 12,
                column: 5,
            },
            "iron_sword",
        );
        assert_eq!(loc.mod_id(), None);
        assert_eq!(
            loc.to_string(),
            "content/items.ron, line 12, column 5, entry `iron_sword`"
        );
    }

    // req: ENG-CORE-064
    #[test]
    fn a_location_in_a_mod_also_names_the_mod() {
        let loc = ContentLocation::new(
            "content/quests.toml",
            Position::KeyPath("quests.lost_ring.stages".into()),
            "lost_ring",
        )
        .in_mod("better_quests");
        assert_eq!(loc.file(), "content/quests.toml");
        assert_eq!(loc.entry(), "lost_ring");
        assert_eq!(loc.mod_id(), Some("better_quests"));
        let text = loc.to_string();
        for part in [
            "content/quests.toml",
            "key `quests.lost_ring.stages`",
            "entry `lost_ring`",
            "mod `better_quests`",
        ] {
            assert!(text.contains(part), "{text:?} lacks {part:?}");
        }
    }

    #[test]
    fn the_fatal_marker_follows_the_severity() {
        enum DiskError {
            Full,
            BadRecord,
        }
        impl Classify for DiskError {
            fn severity(&self) -> Severity {
                match self {
                    DiskError::Full => Severity::Fatal,
                    DiskError::BadRecord => Severity::Recoverable,
                }
            }
        }
        assert!(DiskError::Full.is_fatal());
        assert!(!DiskError::BadRecord.is_fatal());
    }
}
