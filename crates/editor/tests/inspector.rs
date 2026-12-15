//! The inspector and panels driven through egui with scripted input: generic widgets for every
//! schema field type, registered field widgets, a game's panel, and the marks, revert, and
//! confirmation of patched entries (ENG-EDIT, World-editing panels; Panels and game
//! extensions; Content roots).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Ui, vec2};
use mudwright_content::{
    ContentKind, Field, FieldType, KindRegistry, Layer, LogicRegistry, Schema, Value, ValueKind,
    parse_source, validate_stack,
};
use mudwright_editor::{
    Commit, Control, EditError, Edits, EntryOp, FieldView, FieldWidget, FieldWidgets, Foreign,
    Inspected, Inspector, Panel, Panels, RootFiles, Sources, Target, editor_context, editor_frame,
};

/// A content root in the temporary directory, removed when dropped.
struct Root(PathBuf);

impl Root {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir()
            .join("mudwright-editor-inspector")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            fs::write(dir.join(file), text).unwrap();
        }
        Self(dir)
    }

    fn read(&self, file: &str) -> Option<String> {
        fs::read_to_string(self.0.join(file)).ok()
    }

    fn files(&self) -> Vec<(String, String)> {
        let mut out: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (name, fs::read_to_string(e.path()).unwrap())
            })
            .collect();
        out.sort();
        out
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn p(path: &str) -> Vec<String> {
    path.split('.').map(str::to_owned).collect()
}

/// A value with every span cleared, to compare with values built in a test.
fn spanless(value: &ValueKind) -> ValueKind {
    let clear = |v: &Value| Value {
        kind: spanless(&v.kind),
        span: 0..0,
    };
    match value {
        ValueKind::Array(items) => ValueKind::Array(items.iter().map(clear).collect()),
        ValueKind::Table(fields) => ValueKind::Table(
            fields
                .iter()
                .map(|(k, _, v)| (k.clone(), 0..0, clear(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The value at a dotted path; a segment after a list of sub-entries is a sub-entry ID.
fn get<'v>(value: &'v Value, path: &str) -> Option<&'v ValueKind> {
    let mut v = value;
    for seg in path.split('.') {
        v = match &v.kind {
            ValueKind::Array(items) => match seg.parse::<usize>() {
                Ok(i) => items.get(i)?,
                Err(_) => items
                    .iter()
                    .find(|i| i.get("id").and_then(Value::as_str) == Some(seg))?,
            },
            _ => v.get(seg)?,
        };
    }
    Some(&v.kind)
}

fn strings(items: &[&str]) -> ValueKind {
    ValueKind::Array(
        items
            .iter()
            .map(|s| Value {
                kind: ValueKind::String((*s).to_owned()),
                span: 0..0,
            })
            .collect(),
    )
}

fn ints(items: &[i64]) -> ValueKind {
    ValueKind::Array(
        items
            .iter()
            .map(|i| Value {
                kind: ValueKind::Int(*i),
                span: 0..0,
            })
            .collect(),
    )
}

/// Drives one inspector through egui frames with scripted input.
struct Harness<'a> {
    ctx: egui::Context,
    inspector: Inspector,
    widgets: FieldWidgets,
    sources: Sources,
    look: Box<dyn Fn() -> Inspected + 'a>,
    errors: Vec<EditError>,
}

impl<'a> Harness<'a> {
    fn new(
        components: BTreeMap<String, FieldType>,
        widgets: FieldWidgets,
        root: &Path,
        look: impl Fn() -> Inspected + 'a,
    ) -> Self {
        let mut h = Self {
            ctx: editor_context(),
            inspector: Inspector::new(components),
            widgets,
            sources: Sources::new(root),
            look: Box::new(look),
            errors: Vec::new(),
        };
        h.frame(Vec::new());
        h
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 8000.0))),
            events,
            ..RawInput::default()
        };
        let inspected = (self.look)();
        let (inspector, widgets) = (&mut self.inspector, &self.widgets);
        let frame = editor_frame(&self.ctx, input, &mut self.sources, |ui, edits| {
            inspector.ui(ui, &inspected, widgets, edits);
        });
        frame.output.drop_without_applying_deltas();
        self.errors.extend(frame.errors);
    }

    fn click_at(&mut self, pos: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos), button(true)]);
        self.frame(vec![button(false)]);
    }

    fn rect(&self, path: &str, control: Control) -> Rect {
        let path = if path.is_empty() { Vec::new() } else { p(path) };
        self.inspector
            .control_rect(&path, control)
            .unwrap_or_else(|| panic!("no {control:?} drawn for `{}`", path.join(".")))
    }

    fn click(&mut self, path: &str, control: Control) {
        let at = self.rect(path, control).center();
        self.click_at(at);
    }

    /// Clicks a text field, selects its text, and types over it.
    fn type_over(&mut self, path: &str, control: Control, lines: &[&str]) {
        self.click(path, control);
        let mut events = vec![key(Key::A, Modifiers::CTRL | Modifiers::COMMAND)];
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                events.push(key(Key::Enter, Modifiers::NONE));
            }
            events.push(Event::Text((*line).to_owned()));
        }
        self.frame(events);
    }

    /// Types over a single-line field and presses Enter.
    fn enter(&mut self, path: &str, control: Control, text: &str) {
        self.type_over(path, control, &[text]);
        self.frame(vec![key(Key::Enter, Modifiers::NONE)]);
    }

    /// Clicks where nothing is drawn, which takes the focus from a field.
    fn click_away(&mut self) {
        self.click_at(Pos2::new(1590.0, 7990.0));
    }
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// A component's content form with one field of each schema field type but `components`.
fn probe() -> FieldType {
    FieldType::Table(Schema::new(vec![
        Field::required("flag", FieldType::Bool),
        Field::required("count", FieldType::Int),
        Field::required("weight", FieldType::Float),
        Field::optional("note", FieldType::Text),
        Field::optional("title", FieldType::PlayerText),
        Field::optional("target", FieldType::EntryRef("thing".to_owned())),
        Field::optional("spot", FieldType::SubEntryRef("thing".to_owned())),
        Field::optional("mesh", FieldType::AssetPath),
        Field::optional("when", FieldType::Condition),
        Field::optional("then", FieldType::Effects),
        Field::optional("tags", FieldType::List(Box::new(FieldType::Int))),
        Field::optional(
            "parts",
            FieldType::SubEntries(Schema::new(vec![Field::optional("size", FieldType::Int)])),
        ),
        Field::optional(
            "stats",
            FieldType::Table(Schema::new(vec![Field::required("hp", FieldType::Int)])),
        ),
        Field::optional("loot", FieldType::Map(Box::new(FieldType::Int))),
    ]))
}

fn components() -> BTreeMap<String, FieldType> {
    [
        ("probe".to_owned(), probe()),
        (
            "tag".to_owned(),
            FieldType::Table(Schema::new(vec![Field::required("label", FieldType::Text)])),
        ),
        (
            "marker".to_owned(),
            FieldType::Table(Schema::new(vec![Field::optional("seen", FieldType::Bool)])),
        ),
    ]
    .into()
}

fn thing_schema() -> Schema {
    Schema::new(vec![
        Field::optional("count", FieldType::Int),
        Field::optional("components", FieldType::Components),
    ])
}

fn thing_kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "thing".to_owned(),
        schema: thing_schema(),
        cook_version: 1,
        check: None,
    });
    kinds
}

const THINGS: &str = "\
# Test things.
[[thing]]
id = \"box\"
count = 1

[thing.components.probe]
flag = false
count = 1
weight = 1.5
note = \"plain\"
title = \"A box\"
target = \"box\"
spot = \"box#lid\"
mesh = \"meshes/box\"
when = \"gold > 1\"
then = [\"give_item(player, letter)\"]
tags = [1, 2]
parts = [{ id = \"lid\", size = 1 }]
stats = { hp = 3 }
loot = { gold = 1 }

[thing.components.tag]
label = \"x\"
";

/// The box as its file holds it.
fn the_box(root: &Root, kinds: &KindRegistry) -> Value {
    let text = root.read("things.toml").unwrap();
    let parsed = parse_source("things.toml", &text, kinds);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    parsed
        .entries
        .into_iter()
        .find(|e| e.kind == "thing" && e.id == "box")
        .unwrap()
        .fields
}

fn inspect_box(root: &Root, kinds: &KindRegistry) -> Inspected {
    Inspected {
        kind: "thing".to_owned(),
        id: "box".to_owned(),
        root: Vec::new(),
        schema: thing_schema(),
        fields: the_box(root, kinds),
        target: Target::Own {
            file: "things.toml".to_owned(),
        },
    }
}

// req: ENG-EDIT-020
#[test]
fn every_field_type_of_a_component_is_edited_with_the_generic_widgets() {
    let kinds = thing_kinds();
    let root = Root::new("generic", &[("things.toml", THINGS)]);
    let mut h = Harness::new(components(), FieldWidgets::new(), root.path(), || {
        inspect_box(&root, &kinds)
    });
    let at = |path: &str| get(&the_box(&root, &kinds), path).map(spanless);
    let s = |v: &str| Some(ValueKind::String(v.to_owned()));
    let c = "components.probe";

    h.click(&format!("{c}.flag"), Control::Value);
    assert_eq!(at(&format!("{c}.flag")), Some(ValueKind::Bool(true)));
    let texts = [
        ("count", "7", Some(ValueKind::Int(7))),
        ("weight", "2.25", Some(ValueKind::Float(2.25))),
        ("note", "a note", s("a note")),
        ("title", "A big box", s("A big box")),
        ("target", "crate", s("crate")),
        ("spot", "crate#lid", s("crate#lid")),
        ("mesh", "meshes/crate", s("meshes/crate")),
        ("when", "gold > 3", s("gold > 3")),
        ("tags.1", "5", Some(ints(&[1, 5]))),
        ("parts.lid.size", "4", Some(ValueKind::Int(4))),
        ("stats.hp", "9", Some(ValueKind::Int(9))),
        ("loot.gold", "2", Some(ValueKind::Int(2))),
    ];
    for (field, typed, expected) in texts {
        let path = format!("{c}.{field}");
        h.enter(&path, Control::Value, typed);
        let written = path.strip_suffix(".1").unwrap_or(&path);
        assert_eq!(at(written), expected, "{path}");
    }
    let text = root.read("things.toml").unwrap();
    for line in [
        "count = 7",
        "weight = 2.25",
        "spot = \"crate#lid\"",
        "tags = [1, 5]",
        "parts = [{ id = \"lid\", size = 4 }]",
        "stats = { hp = 9 }",
        "# Test things.",
    ] {
        assert!(text.contains(line), "`{line}` not in:\n{text}");
    }

    // Effects are typed one per line, and commit when the field loses focus.
    h.type_over(
        &format!("{c}.then"),
        Control::Value,
        &["give_item(player, letter)", "town.gold = town.gold + 5"],
    );
    h.click_away();
    assert_eq!(
        at(&format!("{c}.then")),
        Some(strings(&[
            "give_item(player, letter)",
            "town.gold = town.gold + 5"
        ]))
    );
    // A list element, a table key, and a component are added.
    h.click(&format!("{c}.tags"), Control::Add);
    assert_eq!(at(&format!("{c}.tags")), Some(ints(&[1, 5, 0])));
    h.enter(&format!("{c}.loot"), Control::Add, "silver");
    assert_eq!(at(&format!("{c}.loot.silver")), Some(ValueKind::Int(0)));
    h.enter("components", Control::Add, "marker");
    assert_eq!(at("components.marker"), Some(ValueKind::Table(Vec::new())));
    // Every registered component is edited the same way, and the entry's own fields too.
    h.enter("components.tag.label", Control::Value, "y");
    assert_eq!(at("components.tag.label"), s("y"));
    h.enter("count", Control::Value, "3");
    assert_eq!(at("count"), Some(ValueKind::Int(3)));
    // Optional fields, list elements, and sub-entries are removed.
    h.click(&format!("{c}.note"), Control::Remove);
    assert_eq!(at(&format!("{c}.note")), None);
    h.click(&format!("{c}.tags.0"), Control::Remove);
    assert_eq!(at(&format!("{c}.tags")), Some(ints(&[5, 0])));
    h.click(&format!("{c}.parts.lid"), Control::Remove);
    assert_eq!(
        at(&format!("{c}.parts")),
        Some(ValueKind::Array(Vec::new()))
    );
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(h.sources.undo_len(), 22, "one history step per commit");
}

// req: ENG-EDIT-020
#[test]
fn a_field_refuses_input_its_type_rejects_before_it_commits() {
    let kinds = thing_kinds();
    let root = Root::new("refuse", &[("things.toml", THINGS)]);
    let mut h = Harness::new(components(), FieldWidgets::new(), root.path(), || {
        inspect_box(&root, &kinds)
    });
    let refused = [
        ("count", "seven"),
        ("weight", "inf"),
        ("target", "Not An Id"),
        ("spot", "crate"),
        ("when", "a < b < c"),
    ];
    for (field, typed) in refused {
        let path = format!("components.probe.{field}");
        h.enter(&path, Control::Value, typed);
        assert!(h.inspector.refusal(&p(&path)).is_some(), "{path}");
    }
    assert_eq!(root.read("things.toml").unwrap(), THINGS);
    assert_eq!(h.sources.undo_len(), 0);
    // Escape drops the input; the field shows the file's value again.
    h.type_over("components.probe.count", Control::Value, &["8"]);
    h.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    assert_eq!(h.inspector.refusal(&p("components.probe.count")), None);
    assert_eq!(root.read("things.toml").unwrap(), THINGS);
}

// req: ENG-EDIT-009
#[test]
fn an_entry_a_later_root_declares_is_shown_and_takes_no_edit() {
    let kinds = thing_kinds();
    let root = Root::new("read-only", &[("things.toml", THINGS)]);
    let mut h = Harness::new(components(), FieldWidgets::new(), root.path(), || {
        Inspected {
            target: Target::ReadOnly,
            ..inspect_box(&root, &kinds)
        }
    });
    // Its fields are drawn, but typing into one and pressing Enter writes nothing.
    h.enter("components.probe.count", Control::Value, "8");
    h.click_away();
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(root.read("things.toml").unwrap(), THINGS);
    assert_eq!(h.sources.undo_len(), 0);
}

/// A field widget for integers: a button that adds one, recording where it was drawn.
struct Bump(Arc<Mutex<Vec<Vec<String>>>>);

impl FieldWidget for Bump {
    fn ui(&self, ui: &mut Ui, field: &FieldView<'_>) -> Option<ValueKind> {
        self.0.lock().unwrap().push(field.path.to_vec());
        let n = match field.value {
            Some(ValueKind::Int(n)) => *n,
            _ => 0,
        };
        ui.button(format!("{n} +1"))
            .clicked()
            .then_some(ValueKind::Int(n + 1))
    }
}

/// A field widget for one component field, which sets it to a fixed value.
struct Heavy;

impl FieldWidget for Heavy {
    fn ui(&self, ui: &mut Ui, _: &FieldView<'_>) -> Option<ValueKind> {
        ui.button("heavy")
            .clicked()
            .then_some(ValueKind::Float(99.0))
    }
}

// req: ENG-EDIT-021
#[test]
fn a_registered_field_widget_replaces_the_generic_one_wherever_its_field_appears() {
    let kinds = thing_kinds();
    let root = Root::new("widget", &[("things.toml", THINGS)]);
    let drawn = Arc::new(Mutex::new(Vec::new()));
    let mut widgets = FieldWidgets::new();
    widgets.register_type(FieldType::Int, Bump(drawn.clone()));
    widgets.register_component_field("probe", "weight", Heavy);
    let mut h = Harness::new(components(), widgets, root.path(), || {
        inspect_box(&root, &kinds)
    });
    // Every integer field, at any depth, is drawn by the widget, and no other field.
    let mut paths: Vec<String> = drawn.lock().unwrap().iter().map(|p| p.join(".")).collect();
    paths.sort();
    paths.dedup();
    assert_eq!(
        paths,
        [
            "components.probe.count",
            "components.probe.loot.gold",
            "components.probe.parts.lid.size",
            "components.probe.stats.hp",
            "components.probe.tags.0",
            "components.probe.tags.1",
            "count",
        ]
    );
    // Its edits commit like the generic widget's.
    let at = |path: &str| get(&the_box(&root, &kinds), path).map(spanless);
    h.click("components.probe.stats.hp", Control::Value);
    assert_eq!(at("components.probe.stats.hp"), Some(ValueKind::Int(4)));
    h.click("components.probe.tags.1", Control::Value);
    assert_eq!(at("components.probe.tags"), Some(ints(&[1, 3])));
    // A widget registered for a component's field replaces the generic one there.
    h.click("components.probe.weight", Control::Value);
    assert_eq!(at("components.probe.weight"), Some(ValueKind::Float(99.0)));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
}

/// A game's panel: a button that adds one to the box's count, through the editor's API.
struct Counter {
    button: Rc<RefCell<Option<Rect>>>,
}

impl Panel for Counter {
    fn title(&self) -> &str {
        "Counter"
    }

    fn ui(&mut self, ui: &mut Ui, edits: &mut Edits<'_>) {
        let r = ui.button("Add one");
        *self.button.borrow_mut() = Some(r.rect);
        if !r.clicked() {
            return;
        }
        let Ok(Some(text)) = edits.read("things.toml") else {
            return;
        };
        let n = text
            .lines()
            .find_map(|l| l.strip_prefix("count = "))
            .and_then(|n| n.parse::<i64>().ok())
            .unwrap_or(0);
        let op = EntryOp::Set {
            kind: "thing".to_owned(),
            id: "box".to_owned(),
            path: vec!["count".to_owned()],
            value: ValueKind::Int(n + 1),
        };
        edits.commit(Commit::new("add one").op("things.toml", op));
    }
}

// req: ENG-EDIT-022
#[test]
fn a_game_panel_edit_is_one_history_step_that_undo_reverts() {
    let root = Root::new("panel", &[("things.toml", THINGS)]);
    let mut sources = Sources::new(root.path());
    let button = Rc::new(RefCell::new(None));
    let mut panels = Panels::new();
    panels.register(Counter {
        button: button.clone(),
    });
    assert_eq!(panels.titles(), ["Counter"]);
    let ctx = editor_context();
    let mut frame = |events: Vec<Event>, sources: &mut Sources| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1200.0))),
            events,
            ..RawInput::default()
        };
        let mut frame = editor_frame(&ctx, input, sources, |ui, edits| {
            panels.show(ui.ctx(), edits);
        });
        let output = std::mem::take(&mut frame.output);
        output.drop_without_applying_deltas();
        frame
    };
    // A window is laid out over its first frames before it takes input.
    for _ in 0..3 {
        frame(Vec::new(), &mut sources);
    }
    let at = button.borrow().unwrap().center();
    let press = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(at), press(true)], &mut sources);
    let done = frame(vec![press(false)], &mut sources);
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    assert_eq!(done.reload.len(), 1, "the commit's file goes to hot reload");
    assert_eq!(done.reload[0].0, "things.toml");
    let text = root.read("things.toml").unwrap();
    assert!(text.contains("id = \"box\"\ncount = 2\n"), "{text}");
    assert_eq!(sources.undo_len(), 1);
    assert_eq!(sources.next_undo().unwrap().label, "add one");
    sources.undo().unwrap();
    assert_eq!(root.read("things.toml").unwrap(), THINGS);
}

const SWORD: &str = "\
# The game's weapons.
[[item]]
id = \"sword\"
name = \"Sword\"
damage = 5
weight = 2.0

[[item.parts]]
id = \"blade\"
sharp = 3

[[item.parts]]
id = \"hilt\"
sharp = 0
";

fn item_schema() -> Schema {
    Schema::new(vec![
        Field::required("name", FieldType::Text),
        Field::required("damage", FieldType::Int),
        Field::optional("weight", FieldType::Float),
        Field::optional(
            "parts",
            FieldType::SubEntries(Schema::new(vec![Field::optional("sharp", FieldType::Int)])),
        ),
    ])
}

fn item_kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: item_schema(),
        cook_version: 1,
        check: None,
    });
    kinds
}

/// The merged sword with a test mod's root as target, as the inspector shows it.
fn inspect_sword(game: &Root, modded: &Root, kinds: &KindRegistry) -> Inspected {
    let layers = [
        Layer {
            mod_id: None,
            files: game.files(),
        },
        Layer {
            mod_id: Some("tweaks".to_owned()),
            files: modded
                .files()
                .into_iter()
                .map(|(name, text)| (format!("tweaks/{name}"), text))
                .collect(),
        },
    ];
    let report = validate_stack(&layers, kinds, &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    let merged = report
        .content
        .get("item", "sword")
        .unwrap()
        .entry
        .fields
        .clone();
    let files = modded.files();
    let target = RootFiles {
        name: "tweaks",
        files: &files,
    };
    let foreign = Foreign::new("item", "sword", "items.toml", &merged, &target, kinds);
    Inspected {
        kind: "item".to_owned(),
        id: "sword".to_owned(),
        root: Vec::new(),
        schema: item_schema(),
        fields: merged,
        target: Target::Foreign(Box::new(foreign)),
    }
}

// req: ENG-EDIT-028
#[test]
fn the_inspector_marks_patched_fields_and_reverting_both_deletes_the_patch() {
    let kinds = item_kinds();
    let game = Root::new("marks-game", &[("items.toml", SWORD)]);
    let modded = Root::new("marks-mod", &[]);
    let mut h = Harness::new(BTreeMap::new(), FieldWidgets::new(), modded.path(), || {
        inspect_sword(&game, &modded, &kinds)
    });
    assert!(h.inspector.marked().is_empty());
    h.enter("damage", Control::Value, "7");
    h.enter("parts.blade.sharp", Control::Value, "9");
    h.frame(Vec::new());
    let mut marked = h.inspector.marked().to_vec();
    marked.sort();
    assert_eq!(marked, [p("damage"), p("parts.blade.sharp")]);
    assert!(modded.read("items.toml").unwrap().contains("patch = true"));
    // Only marked fields offer Revert.
    assert!(
        h.inspector
            .control_rect(&p("name"), Control::Revert)
            .is_none()
    );
    h.click("damage", Control::Revert);
    h.click("parts.blade.sharp", Control::Revert);
    let sword = inspect_sword(&game, &modded, &kinds);
    assert_eq!(get(&sword.fields, "damage"), Some(&ValueKind::Int(5)));
    assert_eq!(
        get(&sword.fields, "parts.blade.sharp"),
        Some(&ValueKind::Int(3))
    );
    assert_eq!(modded.read("items.toml"), None, "no patch left in the mod");
    h.frame(Vec::new());
    assert!(h.inspector.marked().is_empty());
    assert_eq!(
        fs::read_to_string(game.path().join("items.toml")).unwrap(),
        SWORD
    );
    assert!(h.errors.is_empty(), "{:?}", h.errors);
}

// req: ENG-EDIT-029
#[test]
fn removing_a_sub_entry_of_a_patched_entry_asks_before_replacing_the_patch() {
    let kinds = item_kinds();
    let game = Root::new("confirm-game", &[("items.toml", SWORD)]);
    let modded = Root::new("confirm-mod", &[]);
    let mut h = Harness::new(BTreeMap::new(), FieldWidgets::new(), modded.path(), || {
        inspect_sword(&game, &modded, &kinds)
    });
    h.enter("damage", Control::Value, "7");
    let patch = modded.read("items.toml").unwrap();
    // Removing a sub-entry shows a confirmation instead of a commit.
    h.click("parts.hilt", Control::Remove);
    assert!(h.inspector.pending().is_some());
    for _ in 0..2 {
        h.frame(Vec::new());
    }
    assert_eq!(modded.read("items.toml").unwrap(), patch);
    // Cancelling leaves the patch unchanged.
    h.click("", Control::Cancel);
    assert!(h.inspector.pending().is_none());
    assert_eq!(modded.read("items.toml").unwrap(), patch);
    assert_eq!(h.sources.undo_len(), 1);
    // The closed dialog holds input for one more frame.
    h.frame(Vec::new());
    // Confirming writes a replacement holding the merged entry without the sub-entry.
    h.click("parts.hilt", Control::Remove);
    assert!(h.inspector.pending().is_some());
    for _ in 0..2 {
        h.frame(Vec::new());
    }
    h.click("", Control::Confirm);
    assert!(h.inspector.pending().is_none());
    let text = modded.read("items.toml").unwrap();
    assert!(text.contains("replace = true"), "{text}");
    assert!(!text.contains("patch = true"), "{text}");
    let sword = inspect_sword(&game, &modded, &kinds);
    assert_eq!(get(&sword.fields, "parts.hilt"), None);
    assert_eq!(
        get(&sword.fields, "parts.blade.sharp"),
        Some(&ValueKind::Int(3))
    );
    assert_eq!(get(&sword.fields, "damage"), Some(&ValueKind::Int(7)));
    assert_eq!(h.sources.undo_len(), 2);
    assert!(h.errors.is_empty(), "{:?}", h.errors);
}
