//! The platform crate's errors (ENG-PLAT, Failures).

use std::fmt;
use std::io;
use std::path::PathBuf;

use mudwright_core::{Classify, Severity};

/// An error of the platform crate. Every variant is a fatal environment error, since each
/// one stops the start (ENG-ARCH-027).
#[derive(Debug)]
pub enum PlatformError {
    /// A command-line option without its value, or with a value outside its range.
    Option {
        option: &'static str,
        problem: String,
    },
    /// No default location for the user data or cache directory: the OS gave no home.
    NoHome { variable: &'static str },
    /// A user data or cache directory that can't be created.
    CreateDir { path: PathBuf, source: io::Error },
    /// A lock file that can't be created.
    LockFile { path: PathBuf, source: io::Error },
    /// Another instance holds the user data directory's lock.
    AlreadyRunning { path: PathBuf },
    /// SDL failed to initialize.
    SdlInit { cause: String },
    /// No display server is reachable: on Linux, neither Wayland nor X11.
    NoDisplay { cause: String },
    /// The window can't be created.
    Window { cause: String },
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Option { option, problem } => write!(f, "option `{option}`: {problem}"),
            Self::NoHome { variable } => write!(
                f,
                "can't find the user data folder: `{variable}` is not set"
            ),
            Self::CreateDir { path, source } => {
                write!(f, "can't create the folder {}: {source}", path.display())
            }
            Self::LockFile { path, source } => write!(
                f,
                "can't create the lock file in the folder {}: {source}",
                path.display()
            ),
            Self::AlreadyRunning { path } => write!(
                f,
                "the game is already running with the user data folder {}",
                path.display()
            ),
            Self::SdlInit { cause } => write!(f, "SDL failed to initialize: {cause}"),
            Self::NoDisplay { cause } => write!(f, "no display server is reachable: {cause}"),
            Self::Window { cause } => write!(f, "the window can't be created: {cause}"),
        }
    }
}

impl std::error::Error for PlatformError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CreateDir { source, .. } | Self::LockFile { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl Classify for PlatformError {
    fn severity(&self) -> Severity {
        Severity::Fatal
    }
}
