//! The engine's file system locations, their resolution at startup, and the single-instance
//! lock (ENG-PLAT, File system paths).

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use crate::error::PlatformError;

/// The one directory name a game registers, used verbatim on both OSes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameDir(String);

impl GameDir {
    /// The name, which consists of ASCII letters, digits, hyphens, and underscores; any
    /// other name is a bug and panics.
    pub fn new(name: &str) -> Self {
        assert!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "game directory name `{name}` must be ASCII letters, digits, hyphens, and underscores"
        );
        Self(name.to_owned())
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The OS whose conventions the default directories follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
}

impl Os {
    /// The OS the engine was built for.
    pub const CURRENT: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Linux
    };
}

/// The name of the file whose presence next to the executable turns on portable mode.
pub const PORTABLE_MARKER: &str = "portable";
/// The name of the lock file in the user data directory.
pub const LOCK_FILE: &str = "instance.lock";

/// The resolved user data and cache directories (ENG-PLAT, Startup order, step 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    /// Saves, settings, binding overrides, mods, editor state, logs, crash reports.
    pub user_data: PathBuf,
    /// Files that can be regenerated; deleting it is always safe.
    pub cache: PathBuf,
    /// Whether the directories are the portable folders next to the executable.
    pub portable: bool,
}

/// What resolving the directories reads from the process: kept apart so tests can give
/// any OS's environment.
pub struct Environment<'a> {
    /// The OS whose conventions apply.
    pub os: Os,
    /// The directory holding the executable.
    pub exe_dir: &'a Path,
    /// The working directory, for a relative `--user-data` path.
    pub working_dir: &'a Path,
    /// Reads an environment variable.
    pub var: &'a dyn Fn(&str) -> Option<OsString>,
}

impl Environment<'_> {
    /// Runs `f` with the process's own environment.
    pub fn with_process<R>(f: impl FnOnce(&Environment<'_>) -> io::Result<R>) -> io::Result<R> {
        let exe = std::env::current_exe()?;
        let exe_dir = exe.parent().unwrap_or(Path::new("."));
        let working_dir = std::env::current_dir()?;
        let var = |name: &str| std::env::var_os(name);
        f(&Environment {
            os: Os::CURRENT,
            exe_dir,
            working_dir: &working_dir,
            var: &var,
        })
    }

    fn absolute_var(&self, name: &str) -> Option<PathBuf> {
        (self.var)(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }
}

impl Dirs {
    /// Resolves the directories: the `--user-data` option if given, otherwise the portable
    /// folders, otherwise the OS defaults. Nothing is created.
    pub fn resolve(
        game: &GameDir,
        user_data_option: Option<&Path>,
        env: &Environment<'_>,
    ) -> Result<Self, PlatformError> {
        if let Some(path) = user_data_option {
            let user_data = env.working_dir.join(path);
            return Ok(Self {
                cache: user_data.join("cache"),
                user_data,
                portable: false,
            });
        }
        if env.exe_dir.join(PORTABLE_MARKER).exists() {
            return Ok(Self {
                user_data: env.exe_dir.join("data"),
                cache: env.exe_dir.join("cache"),
                portable: true,
            });
        }
        let name = game.as_str();
        match env.os {
            Os::Windows => {
                let local = env
                    .absolute_var("LOCALAPPDATA")
                    .ok_or(PlatformError::NoHome {
                        variable: "LOCALAPPDATA",
                    })?;
                Ok(Self {
                    user_data: local.join(name).join("data"),
                    cache: local.join(name).join("cache"),
                    portable: false,
                })
            }
            Os::Linux => {
                let home = || {
                    env.absolute_var("HOME")
                        .ok_or(PlatformError::NoHome { variable: "HOME" })
                };
                let data = match env.absolute_var("XDG_DATA_HOME") {
                    Some(p) => p,
                    None => home()?.join(".local").join("share"),
                };
                let cache = match env.absolute_var("XDG_CACHE_HOME") {
                    Some(p) => p,
                    None => home()?.join(".cache"),
                };
                Ok(Self {
                    user_data: data.join(name),
                    cache: cache.join(name),
                    portable: false,
                })
            }
        }
    }

    /// Creates either directory if it is absent (step 2), the only write before the lock.
    pub fn create(&self) -> Result<(), PlatformError> {
        for dir in [&self.user_data, &self.cache] {
            fs::create_dir_all(dir).map_err(|source| PlatformError::CreateDir {
                path: dir.clone(),
                source,
            })?;
        }
        Ok(())
    }
}

/// The exclusive lock on the user data directory (ENG-PLAT, Single instance). The OS
/// releases it when the process ends, so a crash never leaves a stale lock.
#[derive(Debug)]
pub struct InstanceLock {
    file: Option<File>,
}

impl InstanceLock {
    /// Takes the lock (step 3). On a file system without lock support, the engine runs
    /// without the check and logs a warning.
    pub fn acquire(user_data: &Path) -> Result<Self, PlatformError> {
        let path = user_data.join(LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| PlatformError::LockFile {
                path: user_data.to_path_buf(),
                source,
            })?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file: Some(file) }),
            Err(TryLockError::WouldBlock) => Err(PlatformError::AlreadyRunning {
                path: user_data.to_path_buf(),
            }),
            Err(TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {
                log::warn!(
                    "the file system of {} can't lock files; running without the single-instance check",
                    user_data.display()
                );
                Ok(Self { file: None })
            }
            Err(TryLockError::Error(source)) => Err(PlatformError::LockFile {
                path: user_data.to_path_buf(),
                source,
            }),
        }
    }

    /// Whether the lock is held; false where the file system can't lock.
    pub fn is_held(&self) -> bool {
        self.file.is_some()
    }
}

#[cfg(test)]
mod tests;
