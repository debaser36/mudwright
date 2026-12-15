use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_core::Position;

use super::*;
use crate::schema::{ContentKind, Field, FieldType, Schema};

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("value", FieldType::Int),
            Field::optional("name", FieldType::PlayerText),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![
            Field::optional("reward", FieldType::EntryRef("item".to_owned())),
            Field::optional(
                "steps",
                FieldType::SubEntries(Schema::new(vec![Field::optional(
                    "text",
                    FieldType::PlayerText,
                )])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn logic() -> LogicRegistry {
    LogicRegistry::new()
}

fn load(files: &[(&str, &str)]) -> ContentStore {
    let files = files
        .iter()
        .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
        .collect();
    let (store, errors) = ContentStore::load(files, &kinds(), &logic());
    assert!(errors.is_empty(), "{errors:?}");
    store
}

fn reload(store: &mut ContentStore, batch: &[(&str, Option<&str>)]) -> ReloadReport {
    let batch = batch
        .iter()
        .map(|(f, t)| ((*f).to_owned(), t.map(str::to_owned)))
        .collect();
    store.reload(batch, &kinds(), &logic())
}

fn value(store: &ContentStore, id: &str) -> Option<i64> {
    match store.get("item", id)?.entry.fields.get("value")?.kind {
        ValueKind::Int(v) => Some(v),
        _ => None,
    }
}

const ITEMS: &str = "[[item]]\nid = \"sword\"\nvalue = 1\n\n[[item]]\nid = \"shield\"\nvalue = 2\n";

// req: ENG-DATA-015
#[test]
fn an_invalid_edit_keeps_the_previous_version_and_valid_ones_apply() {
    let mut store = load(&[("items.toml", ITEMS)]);
    let report = reload(
        &mut store,
        &[(
            "items.toml",
            Some(
                "[[item]]\nid = \"sword\"\nvalue = 10\n\n[[item]]\nid = \"shield\"\nvalue = \"heavy\"\n",
            ),
        )],
    );
    assert_eq!(value(&store, "sword"), Some(10));
    assert_eq!(value(&store, "shield"), Some(2));
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert_eq!(report.errors[0].location.entry(), "shield");
    assert_eq!(report.applied, [("item".to_owned(), "sword".to_owned())]);
}

// req: ENG-DATA-035
#[test]
fn a_syntax_error_keeps_every_entry_of_the_file() {
    let mut store = load(&[("items.toml", ITEMS)]);
    let report = reload(
        &mut store,
        &[(
            "items.toml",
            Some(
                "[[item]]\nid = \"sword\"\nvalue = 10\n\n[[item]]\nid = \"shield\"\nvalue = = 20\n",
            ),
        )],
    );
    assert_eq!(
        (value(&store, "sword"), value(&store, "shield")),
        (Some(1), Some(2))
    );
    assert_eq!(report.errors.len(), 1);
    assert!(matches!(
        report.errors[0].location.position(),
        Position::LineColumn { line: 7, .. }
    ));
    assert!(report.applied.is_empty() && report.removed.is_empty());
}

const QUEST: &str = "[[quest]]\nid = \"smith\"\nreward = \"letter\"\n";

// req: ENG-DATA-039
#[test]
fn a_removed_entry_stays_while_other_content_refers_to_it() {
    let mut store = load(&[
        (
            "items.toml",
            "[[item]]\nid = \"letter\"\n\n[[item]]\nid = \"sword\"\n",
        ),
        ("quests.toml", QUEST),
    ]);
    let report = reload(
        &mut store,
        &[("items.toml", Some("[[item]]\nid = \"sword\"\n"))],
    );
    assert!(store.get("item", "letter").is_some(), "the item stays");
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    let e = report.errors[0].to_string();
    assert!(e.contains("letter") && e.contains("`smith`"), "{e}");
    // Removing the reference afterward removes the item.
    let report = reload(
        &mut store,
        &[("quests.toml", Some("[[quest]]\nid = \"smith\"\n"))],
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(store.get("item", "letter").is_none());
    assert_eq!(report.removed, [("item".to_owned(), "letter".to_owned())]);
}

// req: ENG-DATA-040
#[test]
fn a_removed_entry_nothing_refers_to_is_removed() {
    let mut store = load(&[("items.toml", ITEMS)]);
    let report = reload(
        &mut store,
        &[("items.toml", Some("[[item]]\nid = \"sword\"\nvalue = 1\n"))],
    );
    assert!(report.errors.is_empty());
    assert!(store.get("item", "shield").is_none());
    assert_eq!(report.removed, [("item".to_owned(), "shield".to_owned())]);
    // Deleting the whole file works the same.
    reload(&mut store, &[("items.toml", None)]);
    assert!(store.get("item", "sword").is_none());
}

// req: ENG-DATA-052
#[test]
fn a_failed_file_is_retried_with_every_later_batch() {
    let mut store = load(&[("a.toml", ITEMS)]);
    let report = reload(
        &mut store,
        &[("b.toml", Some("[[item]]\nid = \"shield\"\nvalue = 5\n"))],
    );
    assert_eq!(report.errors.len(), 1, "the paste fails as a duplicate");
    assert!(report.errors[0].message.contains("already exists"));
    assert_eq!(value(&store, "shield"), Some(2));
    // A later batch removes the original; the retry applies the paste.
    let report = reload(
        &mut store,
        &[("a.toml", Some("[[item]]\nid = \"sword\"\nvalue = 1\n"))],
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(value(&store, "shield"), Some(5));
    assert_eq!(store.get("item", "shield").unwrap().entry.file, "b.toml");
    assert!(store.failed_files().is_empty());
}

const STEPS: &str = "[[quest]]\nid = \"smith\"\nsteps = [\n  { id = \"ask_around\", text = \"Ask around.\" },\n  { id = \"find\", text = \"Find him.\" },\n]\n";

fn step_text(store: &ContentStore, step: &str) -> Option<String> {
    let steps = store.get("quest", "smith")?.entry.fields.get("steps")?;
    let ValueKind::Array(list) = &steps.kind else {
        return None;
    };
    list.iter()
        .find(|s| s.get("id").and_then(Value::as_str) == Some(step))?
        .get("text")?
        .as_str()
        .map(str::to_owned)
}

// req: ENG-DATA-013
#[test]
fn running_state_continues_where_its_entry_and_sub_entry_still_exist() {
    let mut store = load(&[("q.toml", STEPS)]);
    assert_eq!(store.resolve("quest", "smith", Some("ask_around")), Ok(()));
    let report = reload(
        &mut store,
        &[(
            "q.toml",
            Some(
                "[[quest]]\nid = \"smith\"\nsteps = [\n  { id = \"arrive\", text = \"Arrive.\" },\n  { id = \"ask_around\", text = \"Ask everyone.\" },\n]\n",
            ),
        )],
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(store.resolve("quest", "smith", Some("ask_around")), Ok(()));
    assert_eq!(
        step_text(&store, "ask_around").as_deref(),
        Some("Ask everyone.")
    );
}

// req: ENG-DATA-014
#[test]
fn running_state_ends_with_a_warning_where_its_sub_entry_is_gone() {
    let mut store = load(&[("q.toml", STEPS)]);
    reload(
        &mut store,
        &[(
            "q.toml",
            Some("[[quest]]\nid = \"smith\"\nsteps = [{ id = \"find\", text = \"Find him.\" }]\n"),
        )],
    );
    let warning = store
        .resolve("quest", "smith", Some("ask_around"))
        .unwrap_err();
    assert!(
        warning.contains("`smith`") && warning.contains("`ask_around`"),
        "{warning}"
    );
    reload(&mut store, &[("q.toml", None)]);
    assert!(store.resolve("quest", "smith", None).is_err());
}

// req: ENG-DATA-030
#[test]
fn a_batch_closes_after_its_quiet_period_or_its_longest_wait() {
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    // One change: closes 100 ms later.
    let mut w = BatchWindow::default();
    w.change(ms(0));
    assert!(!w.close(ms(99)));
    assert!(w.close(ms(100)));
    // A write every 50 ms for 2 s: each batch closes 500 ms after its first change.
    let mut w = BatchWindow::default();
    let mut firsts = Vec::new();
    let mut closes = Vec::new();
    for now in (0..=2_000u64).step_by(10) {
        if now % 50 == 0 {
            if !w.is_open() {
                firsts.push(now);
            }
            w.change(ms(now));
        }
        if w.close(ms(now)) {
            closes.push(now);
        }
    }
    assert!(closes.len() >= 3, "{closes:?}");
    for (first, close) in firsts.iter().zip(&closes) {
        assert_eq!(close - first, 500);
    }
}

// req: ENG-DATA-030
#[test]
fn an_entry_moved_between_files_in_one_batch_keeps_its_running_state() {
    let mut store = load(&[("a.toml", STEPS), ("b.toml", ITEMS)]);
    let moved = format!("{ITEMS}\n{STEPS}");
    let report = reload(&mut store, &[("a.toml", None), ("b.toml", Some(&moved))]);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.removed.is_empty(), "no absence");
    assert_eq!(store.resolve("quest", "smith", Some("ask_around")), Ok(()));
    assert_eq!(store.get("quest", "smith").unwrap().entry.file, "b.toml");
    // Two entries changed together in every write are seen together after every batch.
    for i in 0..20 {
        let text = format!(
            "[[item]]\nid = \"sword\"\nvalue = {i}\n\n[[item]]\nid = \"shield\"\nvalue = {i}\n{STEPS}"
        );
        reload(&mut store, &[("b.toml", Some(&text))]);
        assert_eq!(value(&store, "sword"), value(&store, "shield"));
    }
}

fn vars(store: &ContentStore) -> Vec<Variable> {
    store.entries().flat_map(|c| c.vars.clone()).collect()
}

// req: ENG-DATA-020
#[test]
fn a_removed_or_retyped_unused_variable_is_dropped_or_reset_with_a_warning() {
    let mut store = load(&[(
        "q.toml",
        "[[quest]]\nid = \"smith\"\nvars = { tries = 0, asked = false }\n",
    )]);
    let before = vars(&store);
    let mut values: BTreeMap<String, Value> = before
        .iter()
        .map(|v| (v.full_name.clone(), initial_value(v)))
        .collect();
    values.insert(
        "quest.smith.tries".to_owned(),
        Value {
            kind: ValueKind::Int(3),
            span: 0..0,
        },
    );
    let report = reload(
        &mut store,
        &[(
            "q.toml",
            Some("[[quest]]\nid = \"smith\"\nvars = { tries = 1.5 }\n"),
        )],
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let warnings = store.reconcile_vars(&before, &mut values);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("`quest.smith.asked`") && w.contains("removed"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("`quest.smith.tries`") && w.contains("reset"))
    );
    assert!(!values.contains_key("quest.smith.asked"));
    assert_eq!(values["quest.smith.tries"].kind, ValueKind::Float(1.5));
}

// req: ENG-DATA-059
#[test]
fn a_reference_variable_whose_entry_is_removed_resets_with_one_warning() {
    let mut store = load(&[
        (
            "i.toml",
            "[[item]]\nid = \"letter\"\n\n[[item]]\nid = \"map\"\n",
        ),
        (
            "q.toml",
            "[[quest]]\nid = \"smith\"\nvars = { carried = { ref = \"item\", default = \"letter\" } }\n",
        ),
    ]);
    let before = vars(&store);
    let mut values = BTreeMap::new();
    values.insert(
        "quest.smith.carried".to_owned(),
        Value {
            kind: ValueKind::String("map".to_owned()),
            span: 0..0,
        },
    );
    let report = reload(
        &mut store,
        &[("i.toml", Some("[[item]]\nid = \"letter\"\n"))],
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let warnings = store.reconcile_vars(&before, &mut values);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("`quest.smith.carried`") && warnings[0].contains("`map`"));
    assert_eq!(values["quest.smith.carried"].as_str(), Some("letter"));
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-reload-{}-{}",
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

#[test]
fn the_watcher_reports_changed_added_and_removed_files() {
    let dir = Dir::new();
    std::fs::write(dir.0.join("a.toml"), "x").unwrap();
    std::fs::write(dir.0.join("notes.txt"), "x").unwrap();
    let mut w = SourceWatcher::new(&dir.0);
    assert!(w.poll().is_empty());
    std::fs::write(dir.0.join("a.toml"), "xy").unwrap();
    std::fs::create_dir_all(dir.0.join("sub")).unwrap();
    std::fs::write(dir.0.join("sub/b.toml"), "z").unwrap();
    let mut changed = w.poll();
    changed.sort();
    assert_eq!(
        changed,
        [
            ("a.toml".to_owned(), Some("xy".to_owned())),
            ("sub/b.toml".to_owned(), Some("z".to_owned()))
        ]
    );
    std::fs::remove_file(dir.0.join("a.toml")).unwrap();
    assert_eq!(w.poll(), [("a.toml".to_owned(), None)]);
}

// req: ENG-DATA-015
#[test]
fn an_invalid_edit_keeps_the_previous_version_of_its_own_kind_only() {
    let mut store = load(&[(
        "f.toml",
        "[[item]]\nid = \"sword\"\nvalue = 1\n\n[[quest]]\nid = \"sword\"\nsteps = [{ id = \"a\" }]\n",
    )]);
    let report = reload(
        &mut store,
        &[(
            "f.toml",
            Some(
                "[[item]]\nid = \"sword\"\nvalue = \"sharp\"\n\n[[quest]]\nid = \"sword\"\nsteps = [{ id = \"b\" }]\n",
            ),
        )],
    );
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert_eq!(
        value(&store, "sword"),
        Some(1),
        "the item keeps its previous version"
    );
    assert_eq!(
        store.resolve("quest", "sword", Some("b")),
        Ok(()),
        "the quest applies"
    );
    assert_eq!(report.applied, [("quest".to_owned(), "sword".to_owned())]);
}

fn mod_layer(id: &str, files: &[(&str, &str)]) -> Layer {
    Layer {
        mod_id: Some(id.to_owned()),
        files: files
            .iter()
            .map(|(f, t)| (format!("mods/{id}/{f}"), (*t).to_owned()))
            .collect(),
    }
}

// req: ENG-MOD-026
#[test]
fn a_mods_content_runs_over_the_games_and_hot_reloads() {
    let mut store = load(&[("items.toml", "[[item]]\nid = \"sword\"\nvalue = 1\n")]);
    let statuses = store
        .set_mods(
            vec![mod_layer(
                "a",
                &[(
                    "items.toml",
                    "[[item]]\nid = \"sword\"\npatch = true\nvalue = 5\n\n[[item]]\nid = \"axe\"\nvalue = 3\n",
                )],
            )],
            &kinds(),
            &logic(),
        )
        .to_vec();
    assert!(statuses.iter().all(|s| s.active), "{statuses:?}");
    assert_eq!(value(&store, "sword"), Some(5));
    assert_eq!(value(&store, "axe"), Some(3));

    // Editing one of the mod's items changes only it.
    let report = reload(
        &mut store,
        &[(
            "mods/a/items.toml",
            Some(
                "[[item]]\nid = \"sword\"\npatch = true\nvalue = 5\n\n[[item]]\nid = \"axe\"\nvalue = 4\n",
            ),
        )],
    );
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(report.applied, [("item".to_owned(), "axe".to_owned())]);
    assert_eq!(value(&store, "axe"), Some(4));
    assert_eq!(value(&store, "sword"), Some(5));

    // A game edit stays under the mod's patch; the manifest isn't content.
    let report = reload(
        &mut store,
        &[
            (
                "items.toml",
                Some("[[item]]\nid = \"sword\"\nvalue = 2\n\n[[item]]\nid = \"bow\"\nvalue = 7\n"),
            ),
            ("mods/a/mod.toml", Some("id = \"a\"\n")),
        ],
    );
    assert!(report.errors.is_empty(), "{report:?}");
    assert!(
        report
            .applied
            .contains(&("item".to_owned(), "bow".to_owned()))
    );
    assert_eq!(value(&store, "sword"), Some(5));
    assert_eq!(value(&store, "bow"), Some(7));

    // An invalid edit disables the whole mod, with its error, and the game's content stays.
    let report = reload(
        &mut store,
        &[(
            "mods/a/items.toml",
            Some(
                "[[item]]\nid = \"sword\"\npatch = true\nvalue = 5\n\n[[item]]\nid = \"axe\"\nvalue = \"x\"\n",
            ),
        )],
    );
    assert_eq!(report.errors.len(), 1, "{report:?}");
    assert!(report.errors[0].location.file().starts_with("mods/a/"));
    assert_eq!(report.removed, [("item".to_owned(), "axe".to_owned())]);
    assert_eq!(value(&store, "sword"), Some(2));
    assert!(!store.mod_status()[0].active);

    // Fixing it runs the mod again.
    let report = reload(
        &mut store,
        &[(
            "mods/a/items.toml",
            Some("[[item]]\nid = \"axe\"\nvalue = 9\n"),
        )],
    );
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(value(&store, "axe"), Some(9));
    assert!(store.mod_status()[0].active);
}
