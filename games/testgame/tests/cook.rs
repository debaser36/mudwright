//! The test game's cook mode for data content.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-cook-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cook(root: &Dir, package: &std::path::Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg(mudwright::COOK_CONTENT)
        .arg(&root.0)
        .arg(package)
        .output()
        .unwrap()
}

// req: ENG-DATA-008
#[test]
fn cook_mode_with_one_invalid_entry_exits_non_zero_and_writes_no_package() {
    let root = Dir::new();
    std::fs::write(
        root.0.join("items.toml"),
        "[[item]]\nid = \"sword\"\nvalue = 10\n\n[[item]]\nid = \"shield\"\nvalue = \"heavy\"\n",
    )
    .unwrap();
    let out = Dir::new();
    let package = out.0.join("content.mwpk");
    let result = cook(&root, &package);
    assert_ne!(result.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("items.toml") && stderr.contains("shield"),
        "{stderr}"
    );
    assert!(!package.exists(), "no package is created");
    std::fs::write(&package, b"earlier").unwrap();
    assert_ne!(cook(&root, &package).status.code(), Some(0));
    assert_eq!(
        std::fs::read(&package).unwrap(),
        b"earlier",
        "the package is unchanged"
    );
    std::fs::write(
        root.0.join("items.toml"),
        "[[item]]\nid = \"sword\"\nvalue = 10\n",
    )
    .unwrap();
    let result = cook(&root, &package);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_ne!(std::fs::read(&package).unwrap(), b"earlier");
}

// req: ENG-WORLD-012
#[test]
fn cook_mode_lists_each_region_with_its_areas_and_worst_case() {
    let root = Dir::new();
    std::fs::write(
        root.0.join("world.toml"),
        "[[region]]\nid = \"vale\"\n\n[[place]]\nid = \"town\"\nregion = \"vale\"\nscenery = [{ position = [0, 0, 0], asset = \"houses.bin\" }]\n\n[[place]]\nid = \"crypt\"\nregion = \"vale\"\nload_distance = 20\nscenery = [{ position = [0, -60, 0], asset = \"bones.bin\" }]\n",
    )
    .unwrap();
    std::fs::write(root.0.join("houses.bin"), vec![0u8; 300]).unwrap();
    std::fs::write(root.0.join("bones.bin"), vec![0u8; 200]).unwrap();
    let out = Dir::new();
    let result = cook(&root, &out.0.join("content.mwpk"));
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(stdout.contains("area `town`: 300 bytes"), "{stdout}");
    assert!(stdout.contains("area `crypt`: 200 bytes"), "{stdout}");
    assert!(stdout.contains("500 bytes in crypt, town"), "{stdout}");
    assert!(
        stdout.contains("warning: the place `crypt` has a load distance of 20 m"),
        "{stdout}"
    );
}

// req: ENG-DLG-008
#[test]
fn the_tagging_command_tags_a_root_once() {
    let root = Dir::new();
    let file = root.0.join("talk.dlg");
    let original = "dialogue d\ntopic t for smith\n  menu \"Hi?\"\n  speaker: Hello.\n  player: Bye. #line:abc123\n";
    std::fs::write(&file, original).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_testgame"))
            .arg(mudwright::TAG_LINES)
            .arg(&root.0)
            .output()
            .unwrap()
    };
    let out = run();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("2 tags added, 1 files changed"));
    let text = std::fs::read_to_string(&file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    for line in [lines[2], lines[3]] {
        let (_, tag) = line.rsplit_once(" #line:").expect(line);
        assert!(
            tag.len() == 6
                && tag
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
    }
    assert_eq!(lines[4], "  player: Bye. #line:abc123");
    let out = run();
    assert!(String::from_utf8_lossy(&out.stdout).contains("0 tags added, 0 files changed"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

// req: ENG-DLG-008
#[test]
fn a_seeded_tag_source_drawing_an_existing_tag_writes_an_unused_one() {
    const SEED: u64 = 42;
    let taken = mudwright_world::dialogue::tag_source(SEED)();
    let root = Dir::new();
    // The drawn tag is already used in another file of the root.
    std::fs::write(
        root.0.join("other.dlg"),
        format!("dialogue o\nnode n\n  speaker: Taken. #line:{taken}\n"),
    )
    .unwrap();
    let file = root.0.join("talk.dlg");
    std::fs::write(&file, "dialogue d\nnode n\n  speaker: New.\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg(mudwright::TAG_LINES)
        .arg(&root.0)
        .args([mudwright::TEST_HOOKS, "--test-tag-seed", &SEED.to_string()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(&file).unwrap();
    let (_, tag) = text.lines().nth(2).unwrap().rsplit_once(" #line:").unwrap();
    assert_ne!(tag, taken);
    assert_eq!(tag.len(), 6);
}

// req: ENG-LOC-017
#[test]
fn cook_mode_fails_on_an_icu_syntax_error_in_the_games_own_po_file() {
    let root = Dir::new();
    std::fs::write(
        root.0.join("languages.toml"),
        "[[language]]\nid = \"english\"\ntag = \"en\"\nname = \"English\"\n\n\
         [[language]]\nid = \"german\"\ntag = \"de\"\nname = \"Deutsch\"\n",
    )
    .unwrap();
    std::fs::write(
        root.0.join("texts.toml"),
        "[[text]]\nid = \"hello\"\nmessage = \"Hello\"\n\n\
         [[text]]\nid = \"arrows\"\nmessage = \"{count, plural, one {# arrow} other {# arrows}}\"\n\
         values = [\"count\"]\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.0.join("lang/de")).unwrap();
    let po = |arrows: &str| {
        format!(
            "msgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n\n\
             msgctxt \"text.hello\"\nmsgid \"Hello\"\nmsgstr \"Hallo\"\n\n\
             msgctxt \"text.arrows\"\nmsgid \"{{count, plural, one {{# arrow}} other {{# arrows}}}}\"\n\
             msgstr \"{arrows}\"\n"
        )
    };
    // Line 11 holds the broken translation: its plural lacks a closing brace.
    std::fs::write(
        root.0.join("lang/de/game.po"),
        po("{count, plural, one {# Pfeil} other {# Pfeile}"),
    )
    .unwrap();
    let out = Dir::new();
    let package = out.0.join("content.mwpk");
    let result = cook(&root, &package);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_ne!(result.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("lang/de/game.po:11:"), "{stderr}");
    assert!(!package.exists(), "no package is created");
    // With the translation fixed, the cook succeeds.
    std::fs::write(
        root.0.join("lang/de/game.po"),
        po("{count, plural, one {# Pfeil} other {# Pfeile}}"),
    )
    .unwrap();
    let result = cook(&root, &package);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
