use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use super::*;

/// A fresh directory under the system's temporary directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-paths-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn resolve(
    os: Os,
    exe_dir: &Path,
    option: Option<&Path>,
    vars: &[(&str, &str)],
) -> Result<Dirs, PlatformError> {
    let vars: Vec<(String, OsString)> = vars
        .iter()
        .map(|&(k, v)| (k.to_owned(), OsString::from(v)))
        .collect();
    let var = move |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let env = Environment {
        os,
        exe_dir,
        working_dir: Path::new("/work"),
        var: &var,
    };
    Dirs::resolve(&GameDir::new("Test_Game-1"), option, &env)
}

/// Every file and directory under `dir`, with size and modification time.
fn listing(dir: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let entry = entry.unwrap();
            // The file's own metadata: on Windows, a directory listing's copy can be stale.
            let meta = fs::metadata(entry.path()).unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            }
            out.insert(entry.path(), (meta.len(), meta.modified().unwrap()));
        }
    }
    out
}

#[test]
#[should_panic(expected = "game directory name")]
fn a_game_name_outside_the_allowed_characters_panics() {
    GameDir::new("My Game");
}

// req: ENG-PLAT-026
#[test]
fn the_default_directories_are_the_os_folders() {
    let exe = Path::new("/opt/game");
    // Linux paths are absolute only on Unix.
    if cfg!(unix) {
        let d = resolve(Os::Linux, exe, None, &[("HOME", "/home/p")]).unwrap();
        assert_eq!(d.user_data, Path::new("/home/p/.local/share/Test_Game-1"));
        assert_eq!(d.cache, Path::new("/home/p/.cache/Test_Game-1"));
        let d = resolve(
            Os::Linux,
            exe,
            None,
            &[
                ("HOME", "/home/p"),
                ("XDG_DATA_HOME", "/data"),
                ("XDG_CACHE_HOME", "/cache"),
            ],
        )
        .unwrap();
        assert_eq!(d.user_data, Path::new("/data/Test_Game-1"));
        assert_eq!(d.cache, Path::new("/cache/Test_Game-1"));
        // Relative and empty XDG variables are ignored.
        let d = resolve(
            Os::Linux,
            exe,
            None,
            &[
                ("HOME", "/home/p"),
                ("XDG_DATA_HOME", "rel"),
                ("XDG_CACHE_HOME", ""),
            ],
        )
        .unwrap();
        assert_eq!(d.user_data, Path::new("/home/p/.local/share/Test_Game-1"));
        assert_eq!(d.cache, Path::new("/home/p/.cache/Test_Game-1"));
    }

    // Windows: the local, not the roaming, application data folder.
    let local = if cfg!(windows) {
        r"C:\Users\p\AppData\Local"
    } else {
        "/Users/p/AppData/Local"
    };
    let d = resolve(
        Os::Windows,
        exe,
        None,
        &[("LOCALAPPDATA", local), ("APPDATA", "/roaming")],
    )
    .unwrap();
    assert_eq!(
        d.user_data,
        Path::new(local).join("Test_Game-1").join("data")
    );
    assert_eq!(d.cache, Path::new(local).join("Test_Game-1").join("cache"));
    assert!(!d.user_data.starts_with("/roaming") && !d.cache.starts_with("/roaming"));
    assert!(!d.portable);
}

// req: ENG-PLAT-028
#[test]
fn portable_mode_writes_nothing_in_the_os_folders() {
    let root = TempDir::new();
    let exe_dir = root.0.join("game");
    let home = root.0.join("home");
    fs::create_dir_all(&exe_dir).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(exe_dir.join(PORTABLE_MARKER), "").unwrap();
    let home_str = home.to_str().unwrap();
    let d = resolve(
        Os::CURRENT,
        &exe_dir,
        None,
        &[("HOME", home_str), ("LOCALAPPDATA", home_str)],
    )
    .unwrap();
    assert!(d.portable);
    assert_eq!(d.user_data, exe_dir.join("data"));
    assert_eq!(d.cache, exe_dir.join("cache"));
    d.create().unwrap();
    let lock = InstanceLock::acquire(&d.user_data).unwrap();
    fs::write(d.user_data.join("settings.toml"), "x").unwrap();
    drop(lock);
    assert!(listing(&home).is_empty(), "the OS folders stay absent");
}

// req: ENG-PLAT-056
#[test]
fn the_user_data_option_sets_both_directories() {
    let exe = Path::new("/opt/game");
    let d = resolve(
        Os::Linux,
        exe,
        Some(Path::new("/tmp/run1")),
        &[("HOME", "/home/p")],
    )
    .unwrap();
    assert_eq!(d.user_data, Path::new("/tmp/run1"));
    assert_eq!(d.cache, Path::new("/tmp/run1/cache"));
    // Relative paths resolve against the working directory.
    let d = resolve(Os::Linux, exe, Some(Path::new("run2")), &[]).unwrap();
    assert_eq!(d.user_data, Path::new("/work/run2"));
    // The option overrides portable mode.
    let root = TempDir::new();
    fs::write(root.0.join(PORTABLE_MARKER), "").unwrap();
    let target = root.0.join("elsewhere");
    let d = resolve(Os::CURRENT, &root.0, Some(&target), &[]).unwrap();
    assert!(!d.portable);
    assert_eq!(d.user_data, target);
    assert_eq!(d.cache, target.join("cache"));
}

// req: ENG-PLAT-029
#[test]
fn outside_portable_mode_nothing_lies_in_the_install_directory() {
    let exe = Path::new("/opt/game");
    let vars = if cfg!(windows) {
        [("LOCALAPPDATA", r"C:\Users\p\AppData\Local")]
    } else {
        [("HOME", "/home/p")]
    };
    let d = resolve(Os::CURRENT, exe, None, &vars).unwrap();
    assert!(!d.user_data.starts_with(exe) && !d.cache.starts_with(exe));
}

// req: ENG-PLAT-027
#[test]
fn a_deleted_cache_is_created_again_and_user_data_stays() {
    let root = TempDir::new();
    let d = resolve(Os::CURRENT, &root.0, Some(&root.0.join("u")), &[]).unwrap();
    d.create().unwrap();
    fs::write(d.user_data.join("save.dat"), "save").unwrap();
    fs::write(d.cache.join("shaders.bin"), "cache").unwrap();
    fs::remove_dir_all(&d.cache).unwrap();
    d.create().unwrap();
    assert!(d.cache.is_dir());
    assert_eq!(
        fs::read_to_string(d.user_data.join("save.dat")).unwrap(),
        "save"
    );
}

// req: ENG-PLAT-034
#[test]
fn a_second_instance_finds_the_lock_and_writes_nothing() {
    let root = TempDir::new();
    let d = resolve(Os::CURRENT, &root.0, Some(&root.0.join("u")), &[]).unwrap();
    d.create().unwrap();
    let first = InstanceLock::acquire(&d.user_data).unwrap();
    assert!(first.is_held());
    fs::write(d.user_data.join("log.txt"), "first").unwrap();

    let before = listing(&root.0);
    // The second instance runs startup steps 2 and 3.
    d.create().unwrap();
    let second = InstanceLock::acquire(&d.user_data);
    assert!(
        matches!(second, Err(PlatformError::AlreadyRunning { .. })),
        "{second:?}"
    );
    assert_eq!(listing(&root.0), before);
    assert!(second.unwrap_err().to_string().contains("already running"));

    // The lock goes with the first instance, and the next start succeeds.
    drop(first);
    assert!(InstanceLock::acquire(&d.user_data).unwrap().is_held());
}

// req: ENG-PLAT-051
#[cfg(unix)]
#[test]
fn a_directory_that_cant_be_created_names_the_folder() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempDir::new();
    let read_only = root.0.join("ro");
    fs::create_dir_all(&read_only).unwrap();
    fs::set_permissions(&read_only, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(read_only.join("probe"), "").is_ok() {
        // Running as root: permissions don't stop writes, so nothing can be checked here.
        return;
    }
    let target = read_only.join("data");
    let d = resolve(Os::CURRENT, &root.0, Some(&target), &[]).unwrap();
    let error = d.create().unwrap_err();
    assert!(matches!(error, PlatformError::CreateDir { ref path, .. } if *path == target));
    assert!(error.to_string().contains(&target.display().to_string()));
    assert!(mudwright_core::Classify::is_fatal(&error));

    // A user data directory that exists but where the lock file can't be created.
    let lock_error = InstanceLock::acquire(&read_only).unwrap_err();
    assert!(matches!(lock_error, PlatformError::LockFile { ref path, .. } if *path == read_only));
    fs::set_permissions(&read_only, fs::Permissions::from_mode(0o755)).unwrap();
}
