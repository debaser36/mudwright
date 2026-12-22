//! The test game's export command for translations (ENG-LOC, Exchange format).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_content::{PoEntry, PoFile, parse_po, write_po};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-export-{}-{}",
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

const LANGUAGES: &str = "[[language]]\nid = \"english\"\ntag = \"en\"\nname = \"English\"\n\n\
    [[language]]\nid = \"german\"\ntag = \"de\"\nname = \"Deutsch\"\n\n\
    [[language]]\nid = \"french\"\ntag = \"fr\"\nname = \"Français\"\n";

/// Writes the root's texts, as `(entry ID, message)` pairs.
fn texts(root: &Dir, texts: &[(&str, &str)]) {
    let mut out = String::new();
    for (id, message) in texts {
        out.push_str(&format!(
            "[[text]]\nid = \"{id}\"\nmessage = \"{message}\"\n\n"
        ));
    }
    std::fs::write(root.0.join("texts.toml"), out).unwrap();
}

fn export(root: &Dir) {
    let out = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg(mudwright::EXPORT_TEXT)
        .arg(&root.0)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Every file under the root's `lang` directory, by path relative to it.
fn lang_files(root: &Dir) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.0.join("lang")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let name = path.strip_prefix(&root.0).unwrap().to_string_lossy();
                files.insert(name.replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    files
}

fn read(root: &Dir, path: &str) -> PoFile {
    parse_po(&std::fs::read_to_string(root.0.join(path)).unwrap()).unwrap()
}

/// The entries of a file by key, without their positions in it.
fn by_key(file: &PoFile) -> BTreeMap<String, PoEntry> {
    file.entries
        .iter()
        .filter_map(|e| {
            let key = e.context.clone()?;
            let entry = PoEntry {
                line: 0,
                text_line: 0,
                ..e.clone()
            };
            Some((key, entry))
        })
        .collect()
}

const GAME_FILES: [&str; 2] = ["lang/de/game.po", "lang/fr/game.po"];

/// A root exported once, its German and French files then translated.
fn translated_root() -> Dir {
    let root = Dir::new();
    std::fs::write(root.0.join("languages.toml"), LANGUAGES).unwrap();
    texts(
        &root,
        &[("keep", "Keep"), ("change", "Change"), ("remove", "Remove")],
    );
    export(&root);
    for path in GAME_FILES {
        let mut file = read(&root, path);
        for e in &mut file.entries {
            if e.context.is_some() {
                e.text = format!("{}: {}", &path[5..7], e.id);
            }
        }
        std::fs::write(root.0.join(path), write_po(&file)).unwrap();
    }
    root
}

// req: ENG-LOC-009
#[test]
fn an_export_after_adding_changing_and_removing_a_text_changes_exactly_those_three_entries() {
    let root = translated_root();
    let before: Vec<_> = GAME_FILES.iter().map(|p| read(&root, p)).collect();

    texts(
        &root,
        &[("keep", "Keep"), ("change", "Changed"), ("add", "Added")],
    );
    export(&root);
    for (path, old) in GAME_FILES.iter().zip(&before) {
        let lang = &path[5..7];
        let new = read(&root, path);
        assert_eq!(new.entries[0].text, old.entries[0].text, "{path}: header");
        let (old, new) = (by_key(old), by_key(&new));
        let changed: Vec<&str> = new
            .iter()
            .filter(|(k, e)| old.get(*k) != Some(*e))
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(
            changed,
            ["text.add", "text.change", "text.remove"],
            "{path}"
        );
        assert_eq!(old.len() + 1, new.len());

        let add = &new["text.add"];
        assert_eq!((add.id.as_str(), add.text.as_str()), ("Added", ""));
        assert!(!add.fuzzy() && !add.obsolete);
        let change = &new["text.change"];
        assert_eq!(change.id, "Changed");
        assert_eq!(change.text, format!("{lang}: Change"));
        assert!(change.fuzzy());
        assert_eq!(change.previous_id.as_deref(), Some("Change"));
        let remove = &new["text.remove"];
        assert!(remove.obsolete);
        assert_eq!(remove.text, format!("{lang}: Remove"));
    }

    // A second export changes no byte.
    let snapshot = lang_files(&root);
    export(&root);
    assert_eq!(lang_files(&root), snapshot);

    // Restoring the removed text revives its translation.
    texts(
        &root,
        &[
            ("keep", "Keep"),
            ("change", "Changed"),
            ("add", "Added"),
            ("remove", "Remove"),
        ],
    );
    export(&root);
    for path in GAME_FILES {
        let remove = &by_key(&read(&root, path))["text.remove"];
        assert!(!remove.obsolete && !remove.fuzzy(), "{path}");
        assert_eq!(remove.text, format!("{}: Remove", &path[5..7]));
    }
}

/// Whether GNU gettext's `msgfmt` accepts a file: its exit code and what it printed.
fn msgfmt_check(path: &Path) -> (bool, String) {
    let out = Command::new("msgfmt")
        .args(["--check", "-o"])
        .arg(if cfg!(windows) { "NUL" } else { "/dev/null" })
        .arg(path)
        .env("LC_ALL", "C")
        .output()
        .expect("msgfmt runs: the dev shell provides GNU gettext");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

// req: ENG-LOC-010
#[test]
#[cfg_attr(
    windows,
    ignore = "tool: GNU gettext's msgfmt comes with the Linux dev shell"
)]
fn msgfmt_check_reports_no_error_for_any_file_the_export_writes() {
    let root = translated_root();
    // Fuzzy entries with previous messages, obsolete ones, and strings that need escapes.
    texts(
        &root,
        &[
            ("keep", "Keep \\\"this\\\"\\nover two lines"),
            ("change", "Changed\\ttabbed"),
            ("add", "{count, plural, one {# item} other {# items}}"),
        ],
    );
    export(&root);
    let files = lang_files(&root);
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "lang/de/engine.po",
            "lang/de/game.po",
            "lang/engine.pot",
            "lang/fr/engine.po",
            "lang/fr/game.po",
            "lang/game.pot"
        ]
    );
    for name in files.keys() {
        let (ok, stderr) = msgfmt_check(&root.0.join(name));
        assert!(ok, "{name}: {stderr}");
        assert!(!stderr.contains("error"), "{name}: {stderr}");
        // A language's file has a complete header too; only templates lack a language.
        if name.ends_with(".po") {
            assert!(stderr.is_empty(), "{name}: {stderr}");
        }
    }
}
