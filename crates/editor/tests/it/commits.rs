//! Commits written to source files, the check that keeps text outside the edited entries, and
//! the undo history, on files in a temporary target root (ENG-EDIT, Edits reach sources on
//! commit; Undo; Rewriting sources).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use mudwright_content::{Value, ValueKind};
use mudwright_core::math::Vec3;
use mudwright_editor::{Commit, EditError, EditorState, EntryOp, HISTORY_LIMIT, Sources};

/// A target root in the temporary directory, removed when dropped.
struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir()
            .join("mudwright-editor-tests")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, file: &str) -> Option<String> {
        fs::read_to_string(self.0.join(file)).ok()
    }

    fn set_read_only(&self, file: &str, yes: bool) {
        let path = self.0.join(file);
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(yes);
        fs::set_permissions(path, perms).unwrap();
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        // A read-only file can't be removed on Windows.
        if let Ok(files) = fs::read_dir(&self.0) {
            for f in files.flatten() {
                if let Ok(meta) = f.metadata() {
                    let mut perms = meta.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(f.path(), perms);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// SplitMix64: a small seeded generator, so every run makes the same commits.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// Comments, mixed kinds, and entries of one kind scattered between others, with a
/// sub-table of the second `npc` after an `item`.
const TOWN: &str = "# Smithy district.\n\n[[npc]]\nid = \"smith\"\nname = \"Hilde\" # the smith\n\
hp = 10\n\n# Her wares.\n[[item]]\nid = \"sword\"\nweight = 3.5\n[item.look]\nmesh = \"sword.glb\"\n\n\
[[npc]]\nid = \"baker\"\nname = \"Ott\"\n[npc.routine]\nstart = 6\n\n[[item]]\nid = \"bread\"\n\
weight = 0.2\n\n# The baker's hat, written apart.\n[npc.look]\nhat = true\n";

/// An entry whose dotted keys are interleaved with other keys, which `toml_edit` regroups
/// whenever it writes the file (its documented limitation; ADR-0008).
const GATE: &str = "[[npc]]\nid = \"guard\"\nhp = 5\n\n[[npc]]\nid = \"mayor\"\nlook.hat = true\n\
name = \"Ada\"\nlook.coat = \"red\"\n\n# Keys.\n[[item]]\nid = \"key\"\n";

const MARKET: &str = "[[stall]]\nid = \"fish\"\nopen = 8 # dawn\n[[stall.ware]]\nid = \"cod\"\n\
price = 2\n\n[[item]]\nid = \"net\"\nweight = 1.0\n[[stall]]\nid = \"fruit\"\nopen = 9\n";

fn set(kind: &str, id: &str, path: &[&str], value: ValueKind) -> EntryOp {
    EntryOp::Set {
        kind: kind.to_owned(),
        id: id.to_owned(),
        path: path.iter().map(|s| (*s).to_owned()).collect(),
        value,
    }
}

fn v(kind: ValueKind) -> Value {
    Value { kind, span: 0..0 }
}

/// The entries of a file, by kind and ID.
fn entries(text: &str) -> Vec<(String, String)> {
    let table: toml::Table = toml::from_str(text).unwrap();
    let mut out = Vec::new();
    for (kind, items) in &table {
        for item in items.as_array().into_iter().flatten() {
            if let Some(id) = item.get("id").and_then(|i| i.as_str()) {
                out.push((kind.clone(), id.to_owned()));
            }
        }
    }
    out
}

fn random_value(rng: &mut Rng, depth: u32) -> ValueKind {
    match rng.below(if depth == 0 { 7 } else { 4 }) {
        0 => ValueKind::Int(rng.next() as i64 >> rng.below(60)),
        1 => ValueKind::Float(f64::from(rng.below(100_000) as u32) / 64.0 - 700.0),
        2 => {
            // No `[` or `#`, so no line of a multi-line string reads as a header or a comment
            // to the line-based check below.
            let chars = ['a', 'b', ' ', '"', '\\', '\n', 'é', '\''];
            ValueKind::String((0..rng.below(12)).map(|_| *rng.pick(&chars)).collect())
        }
        3 => ValueKind::Bool(rng.below(2) == 0),
        4 => ValueKind::Array(
            (0..rng.below(4))
                .map(|_| v(random_value(rng, depth + 1)))
                .collect(),
        ),
        _ => ValueKind::Table(
            ["x", "y", "z"][..1 + rng.below(3)]
                .iter()
                .map(|k| ((*k).to_owned(), 0..0, v(random_value(rng, depth + 1))))
                .collect(),
        ),
    }
}

/// A random edit to a random entry of a file's text: a set of a new or existing field, a
/// removal, or a new entry.
fn random_op(rng: &mut Rng, text: &str, fresh: &mut u32) -> EntryOp {
    let paths: [&[&str]; 7] = [
        &["hp"],
        &["name"],
        &["weight"],
        &["look", "hat"],
        &["routine", "start"],
        &["pos", "x"],
        &["tags"],
    ];
    let list = entries(text);
    if list.is_empty() || rng.below(10) == 0 {
        *fresh += 1;
        let kind = *rng.pick(&["npc", "item"]);
        return EntryOp::Append {
            kind: kind.to_owned(),
            id: format!("new_{fresh}"),
            fields: vec![("hp".to_owned(), random_value(rng, 0))],
        };
    }
    let (kind, id) = rng.pick(&list).clone();
    let path = rng.pick(&paths);
    // Deletes keep a few entries in each file, so the file stays.
    if list.len() > 3 && rng.below(12) == 0 {
        return EntryOp::Delete { kind, id };
    }
    if rng.below(4) == 0 {
        EntryOp::Remove {
            kind,
            id,
            path: path.iter().map(|s| (*s).to_owned()).collect(),
        }
    } else {
        set(&kind, &id, path, random_value(rng, 0))
    }
}

/// The text outside the given entries, found line by line, independently of the editor:
/// a header line starts a range, together with the comment and blank lines right above it;
/// `[[kind]]` starts an entry, and `[kind.…]` continues the last entry of `kind`.
fn outside_by_lines(text: &str, edited: &BTreeSet<(String, String)>) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut owner_of_line = vec![None::<(String, String)>; lines.len()];
    let mut last_of_kind: Vec<(String, (String, String))> = Vec::new();
    let mut current = None;
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with('[') {
            let name = line.trim_start_matches('[');
            let name = &name[..name.find(']').unwrap()];
            let kind = name.split('.').next().unwrap().trim().to_owned();
            current = if line.starts_with("[[") && !name.contains('.') {
                let id = lines[i + 1..]
                    .iter()
                    .find_map(|l| l.strip_prefix("id = \""))
                    .map(|l| l[..l.find('"').unwrap()].to_owned())
                    .unwrap();
                last_of_kind.retain(|(k, _)| *k != kind);
                last_of_kind.push((kind.clone(), (kind, id.clone())));
                last_of_kind.last().map(|(_, o)| o.clone())
            } else {
                last_of_kind
                    .iter()
                    .find(|(k, _)| *k == kind)
                    .map(|(_, o)| o.clone())
            };
            let mut j = i;
            while j > 0 && {
                let above = lines[j - 1].trim();
                above.is_empty() || above.starts_with('#')
            } {
                j -= 1;
                owner_of_line[j] = current.clone();
            }
        }
        owner_of_line[i] = current.clone();
    }
    lines
        .iter()
        .zip(owner_of_line)
        .filter(|(_, owner)| owner.as_ref().is_none_or(|o| !edited.contains(o)))
        .map(|(l, _)| *l)
        .collect()
}

fn toml_value(kind: &ValueKind) -> toml::Value {
    match kind {
        ValueKind::Bool(b) => toml::Value::Boolean(*b),
        ValueKind::Int(i) => toml::Value::Integer(*i),
        ValueKind::Float(f) => toml::Value::Float(*f),
        ValueKind::String(s) | ValueKind::Datetime(s) => toml::Value::String(s.clone()),
        ValueKind::Array(items) => {
            toml::Value::Array(items.iter().map(|i| toml_value(&i.kind)).collect())
        }
        ValueKind::Table(fields) => toml::Value::Table(
            fields
                .iter()
                .map(|(k, _, v)| (k.clone(), toml_value(&v.kind)))
                .collect(),
        ),
    }
}

/// The field at a path of an entry in a file's text.
fn field(text: &str, kind: &str, id: &str, path: &[String]) -> Option<toml::Value> {
    let table: toml::Table = toml::from_str(text).unwrap();
    let entry = table[kind]
        .as_array()?
        .iter()
        .find(|e| e.get("id").and_then(|i| i.as_str()) == Some(id))?;
    path.iter().try_fold(entry, |at, key| at.get(key)).cloned()
}

// req: ENG-EDIT-005
#[test]
fn a_thousand_random_commits_keep_every_byte_outside_their_entries() {
    let root = Root::new("random-commits");
    let files = [
        ("town.toml", TOWN),
        ("gate.toml", GATE),
        ("market.toml", MARKET),
    ];
    for (file, text) in files {
        root.write(file, text);
    }
    let mut sources = Sources::new(&root.0);
    let mut rng = Rng(0x5EED_0005);
    let mut fresh = 0;
    let (mut applied, mut refused, mut invalid) = (0, 0, 0);
    for _ in 0..1000 {
        let (file, _) = *rng.pick(&files);
        let old = root.read(file).unwrap();
        // One or two edits, each to an entry of its own, so each edit's result can be checked.
        let mut commit = Commit::new("random");
        let mut edited = BTreeSet::new();
        let mut ops = Vec::new();
        for _ in 0..1 + rng.below(2) {
            let op = random_op(&mut rng, &old, &mut fresh);
            let (EntryOp::Set { kind, id, .. }
            | EntryOp::Remove { kind, id, .. }
            | EntryOp::Push { kind, id, .. }
            | EntryOp::Delete { kind, id }
            | EntryOp::Append { kind, id, .. }) = &op;
            if edited.insert((kind.clone(), id.clone())) {
                commit = commit.op(file, op.clone());
                ops.push(op);
            }
        }
        match sources.commit(&commit) {
            Ok(_) => {
                applied += 1;
                let new = root.read(file).unwrap();
                assert_eq!(
                    outside_by_lines(&old, &edited),
                    outside_by_lines(&new, &edited),
                    "text outside {edited:?} changed:\n{old}\n--- became ---\n{new}"
                );
                for op in &ops {
                    match op {
                        EntryOp::Set {
                            kind,
                            id,
                            path,
                            value,
                        } => assert_eq!(
                            field(&new, kind, id, path),
                            Some(toml_value(value)),
                            "{op:?}"
                        ),
                        EntryOp::Remove { kind, id, path } => {
                            assert_eq!(field(&new, kind, id, path), None, "{op:?}")
                        }
                        EntryOp::Append { kind, id, .. } => {
                            assert!(entries(&new).contains(&(kind.clone(), id.clone())))
                        }
                        EntryOp::Delete { kind, id } => {
                            assert!(!entries(&new).contains(&(kind.clone(), id.clone())))
                        }
                        EntryOp::Push { .. } => unreachable!("the random edits push nothing"),
                    }
                }
            }
            Err(e) => {
                assert_eq!(root.read(file).unwrap(), old, "{e}");
                match e {
                    EditError::Reformat { file: f } => {
                        assert_eq!(f, "gate.toml");
                        refused += 1;
                    }
                    EditError::Invalid { .. } => invalid += 1,
                    other => panic!("{other}"),
                }
            }
        }
    }
    assert!(applied > 800, "{applied} applied");
    assert!(refused > 0, "no commit was refused");
    assert!(invalid > 0, "no edit was invalid");
}

// req: ENG-EDIT-005
#[test]
fn a_commit_that_toml_edit_would_reorder_is_refused_and_the_file_stays_byte_identical() {
    let root = Root::new("reorder");
    root.write("gate.toml", GATE);
    let mut sources = Sources::new(&root.0);
    let guard =
        Commit::new("guard hp").op("gate.toml", set("npc", "guard", &["hp"], ValueKind::Int(6)));
    let err = sources.commit(&guard).unwrap_err();
    assert_eq!(
        err,
        EditError::Reformat {
            file: "gate.toml".into()
        }
    );
    assert!(err.to_string().contains("gate.toml"), "{err}");
    assert_eq!(root.read("gate.toml").unwrap(), GATE);
    assert_eq!(sources.undo_len(), 0);
    // The reorder lies inside the mayor, so a commit to the mayor is written, and the
    // file's layout is tidy from then on.
    let mayor = Commit::new("mayor").op(
        "gate.toml",
        set("npc", "mayor", &["name"], ValueKind::String("Bea".into())),
    );
    sources.commit(&mayor).unwrap();
    sources.commit(&guard).unwrap();
    assert!(
        root.read("gate.toml")
            .unwrap()
            .starts_with("[[npc]]\nid = \"guard\"\nhp = 6\n")
    );
}

// req: ENG-EDIT-004
#[test]
fn a_hand_edit_since_the_last_commit_is_kept_by_the_next_commit() {
    let root = Root::new("hand-edit");
    root.write("town.toml", TOWN);
    let mut sources = Sources::new(&root.0);
    sources
        .commit(&Commit::new("hp").op(
            "town.toml",
            set("npc", "smith", &["hp"], ValueKind::Int(11)),
        ))
        .unwrap();
    let hand = root
        .read("town.toml")
        .unwrap()
        .replace("weight = 3.5\n", "weight = 4.0  # by hand\n");
    root.write("town.toml", &hand);
    sources
        .commit(&Commit::new("name").op(
            "town.toml",
            set("npc", "baker", &["name"], ValueKind::String("Otto".into())),
        ))
        .unwrap();
    let after = root.read("town.toml").unwrap();
    assert!(after.contains("weight = 4.0  # by hand\n"), "{after}");
    assert!(
        after.contains("hp = 11\n") && after.contains("name = \"Otto\""),
        "{after}"
    );
}

// req: ENG-EDIT-006
#[test]
fn undoing_fifty_random_commits_across_ten_files_restores_every_file() {
    let root = Root::new("undo-fifty");
    // Eight files exist; two come into being through a commit's new entry.
    let files: Vec<String> = (0..10).map(|i| format!("area{i}/content.toml")).collect();
    for (i, file) in files.iter().enumerate().take(8) {
        root.write(file, [TOWN, MARKET, GATE][i % 3]);
    }
    let snapshot = |root: &Root| files.iter().map(|f| root.read(f)).collect::<Vec<_>>();
    let before = snapshot(&root);
    let mut sources = Sources::new(&root.0);
    let mut rng = Rng(0x5EED_0006);
    let mut fresh = 0;
    while sources.undo_len() < 50 {
        let file = rng.pick(&files);
        let text = root.read(file).unwrap_or_default();
        let op = random_op(&mut rng, &text, &mut fresh);
        let _ = sources.commit(&Commit::new("random").op(file, op));
    }
    let after = snapshot(&root);
    assert!(before[8].is_none() && before[9].is_none());
    assert!(
        after[8].is_some() || after[9].is_some(),
        "no commit made a file"
    );
    for _ in 0..50 {
        sources.undo().unwrap();
    }
    assert_eq!(snapshot(&root), before);
    assert_eq!(sources.undo(), Err(EditError::NothingToUndo));
    for _ in 0..50 {
        sources.redo().unwrap();
    }
    assert_eq!(snapshot(&root), after);
}

// req: ENG-EDIT-007
#[test]
fn a_step_whose_file_changed_by_hand_cant_be_undone_and_names_the_file() {
    let root = Root::new("blocked-undo");
    root.write("town.toml", TOWN);
    root.write("market.toml", MARKET);
    let mut sources = Sources::new(&root.0);
    sources
        .commit(&Commit::new("open").op(
            "market.toml",
            set("stall", "fish", &["open"], ValueKind::Int(7)),
        ))
        .unwrap();
    sources
        .commit(&Commit::new("hp").op(
            "town.toml",
            set("npc", "smith", &["hp"], ValueKind::Int(12)),
        ))
        .unwrap();
    let hand = root
        .read("town.toml")
        .unwrap()
        .replace("hp = 12", "hp = 13");
    root.write("town.toml", &hand);
    let err = sources.undo().unwrap_err();
    assert_eq!(
        err,
        EditError::Changed {
            file: "town.toml".into()
        }
    );
    assert!(err.to_string().contains("town.toml"), "{err}");
    assert_eq!(root.read("town.toml").unwrap(), hand);
    // The older step stays blocked behind it until the history up to it is discarded.
    assert_eq!(sources.undo().unwrap_err(), err);
    assert!(
        root.read("market.toml")
            .unwrap()
            .contains("open = 7 # dawn")
    );
    sources.discard_undo();
    assert_eq!(sources.undo(), Err(EditError::NothingToUndo));
    assert_eq!(root.read("town.toml").unwrap(), hand);
}

// req: ENG-EDIT-008
#[test]
fn a_commit_to_a_read_only_file_names_it_and_leaves_the_history_unchanged() {
    let root = Root::new("read-only");
    root.write("town.toml", TOWN);
    let mut sources = Sources::new(&root.0);
    sources
        .commit(&Commit::new("hp").op(
            "town.toml",
            set("npc", "smith", &["hp"], ValueKind::Int(12)),
        ))
        .unwrap();
    let before = root.read("town.toml").unwrap();
    root.set_read_only("town.toml", true);
    let commit = Commit::new("hp").op(
        "town.toml",
        set("npc", "smith", &["hp"], ValueKind::Int(14)),
    );
    let err = sources.commit(&commit).unwrap_err();
    assert!(
        matches!(&err, EditError::Io { file, .. } if file == "town.toml"),
        "{err:?}"
    );
    assert!(
        err.to_string().contains("town.toml") && err.to_string().contains("read-only"),
        "{err}"
    );
    assert_eq!(root.read("town.toml").unwrap(), before);
    assert_eq!((sources.undo_len(), sources.redo_len()), (1, 0));
}

// req: ENG-EDIT-032
#[test]
fn a_commit_to_five_files_with_the_third_read_only_changes_none_of_them() {
    let root = Root::new("all-or-none");
    let files: Vec<String> = (1..=5).map(|i| format!("f{i}.toml")).collect();
    for f in &files {
        root.write(f, TOWN);
    }
    root.set_read_only("f3.toml", true);
    let mut sources = Sources::new(&root.0);
    let commit = files.iter().fold(Commit::new("five"), |c, f| {
        c.op(f, set("npc", "smith", &["hp"], ValueKind::Int(99)))
    });
    let err = sources.commit(&commit).unwrap_err();
    assert_eq!(err.file(), Some("f3.toml"), "{err}");
    for f in &files {
        assert_eq!(root.read(f).unwrap(), TOWN, "{f}");
    }
    assert_eq!(sources.undo_len(), 0);
}

// req: ENG-EDIT-034
#[test]
fn the_history_holds_the_last_thousand_steps_and_a_commit_drops_the_redo_steps() {
    let root = Root::new("history");
    root.write("gate.toml", "[[npc]]\nid = \"guard\"\nhp = 0\n");
    let mut sources = Sources::new(&root.0);
    let hp =
        |n: i64| Commit::new("hp").op("gate.toml", set("npc", "guard", &["hp"], ValueKind::Int(n)));
    for n in 1..=1001 {
        sources.commit(&hp(n)).unwrap();
    }
    assert_eq!(HISTORY_LIMIT, 1000);
    for _ in 0..1000 {
        sources.undo().unwrap();
    }
    let err = sources.undo().unwrap_err();
    assert_eq!(err, EditError::NothingToUndo);
    assert_eq!(err.to_string(), "nothing left to undo");
    // The oldest step was dropped, so its change stays.
    assert_eq!(
        root.read("gate.toml").unwrap(),
        "[[npc]]\nid = \"guard\"\nhp = 1\n"
    );
    for _ in 0..1000 {
        sources.redo().unwrap();
    }
    sources.undo().unwrap();
    sources.undo().unwrap();
    sources.commit(&hp(5000)).unwrap();
    assert_eq!(sources.redo(), Err(EditError::NothingToRedo));
    assert_eq!(sources.undo_len(), 999);
}

const KILL: &str = "MUDWRIGHT_EDITOR_KILL_ROOT";

/// The child of the next test: commits, then dies at once, as a killed process would.
#[test]
fn kill_child() {
    let Ok(root) = std::env::var(KILL) else {
        return;
    };
    let mut sources = Sources::new(Path::new(&root));
    sources
        .commit(&Commit::new("hp").op(
            "town.toml",
            set("npc", "smith", &["hp"], ValueKind::Int(77)),
        ))
        .unwrap();
    std::process::abort();
}

// req: ENG-EDIT-001
#[test]
fn a_commit_is_in_its_file_when_the_process_dies_right_after_it() {
    let root = Root::new("killed");
    root.write("town.toml", TOWN);
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "commits::kill_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(KILL, &root.0)
        .output()
        .unwrap();
    assert!(!out.status.success(), "the child wasn't killed: {out:?}");
    // The next editor session reads the committed change from the source file.
    let sources = Sources::new(&root.0);
    let text = sources.read("town.toml").unwrap().unwrap();
    assert_eq!(text, TOWN.replace("hp = 10\n", "hp = 77\n"));
}

/// A place whose entities are written inline, and one with `[[place.entities]]` tables.
const YARDS: &str = "[[place]]\nid = \"yard\"\nentities = [{ id = \"a\", position = [1.0, 0.0, 0.0] }, { id = \"b\", position = [2.0, 0.0, 0.0] }]  # both\n\n[[place]]\nid = \"barn\"\n\n[[place.entities]]\nid = \"c\"\nposition = [3.0, 0.0, 0.0] # by the door\n\n[[place.entities]]\nid = \"d\"\n";

fn floats(v: [f64; 3]) -> ValueKind {
    ValueKind::Array(
        v.map(|f| Value {
            kind: ValueKind::Float(f),
            span: 0..0,
        })
        .to_vec(),
    )
}

// req: ENG-EDIT-005
#[test]
fn a_path_through_a_list_of_sub_entries_changes_only_the_item_it_names() {
    let root = Root::new("items");
    root.write("yards.toml", YARDS);
    let mut sources = Sources::new(&root.0);
    let commit = Commit::new("move")
        .op(
            "yards.toml",
            set(
                "place",
                "yard",
                &["entities", "b", "position"],
                floats([7.5, 0.0, 0.0]),
            ),
        )
        .op(
            "yards.toml",
            set(
                "place",
                "barn",
                &["entities", "c", "position"],
                floats([8.0, 0.0, 0.0]),
            ),
        );
    sources.commit(&commit).unwrap();
    assert_eq!(
        root.read("yards.toml").unwrap(),
        YARDS
            .replace("[2.0, 0.0, 0.0]", "[7.5, 0.0, 0.0]")
            .replace("[3.0, 0.0, 0.0]", "[8.0, 0.0, 0.0]")
    );
    for (path, says) in [
        (&["entities", "z", "position"][..], "holds no item `z`"),
        (&["entities", "b", "id"][..], "only through a rename"),
    ] {
        let commit = Commit::new("bad").op(
            "yards.toml",
            set("place", "yard", path, floats([0.0, 0.0, 0.0])),
        );
        let error = sources.commit(&commit).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
    }
}

// req: ENG-EDIT-025
#[test]
fn the_editor_state_is_read_back_and_a_broken_file_counts_as_none() {
    let root = Root::new("state");
    let path = root.0.join("data").join("editor.toml");
    assert_eq!(EditorState::load(&path), None);
    let state = EditorState {
        region: "vale".to_owned(),
        camera: Vec3::new(-1234.567, 8.9, 0.001),
        music: true,
    };
    state.store(&path).unwrap();
    assert_eq!(EditorState::load(&path), Some(state));
    // A file without the music toggle has it off.
    std::fs::write(&path, "region = \"vale\"\ncamera = [1.0, 2.0, 3.0]\n").unwrap();
    assert!(!EditorState::load(&path).unwrap().music);
    for broken in [
        "region = ",
        "region = \"vale\"\ncamera = [1.0, 2.0]\n",
        "region = \"vale\"\ncamera = [1.0, nan, 2.0]\n",
    ] {
        std::fs::write(&path, broken).unwrap();
        assert_eq!(EditorState::load(&path), None, "{broken}");
    }
}
