//! The dedicated views driven through egui with scripted input: the character view's fields,
//! notes, routine timeline, and selected period, the item view and where an item is held,
//! and field widgets inside both views (ENG-EDIT, Dedicated views; Panels and game
//! extensions).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::epaint::Shape;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Ui, vec2};
use mudwright_content::{FieldType, KindRegistry, ValueKind, parse_source};
use mudwright_ecs::World;
use mudwright_editor::{
    CharacterView, Control, Edits, FieldView, FieldWidget, FieldWidgets, Held, Inspected,
    Inspector, ItemView, RootFiles, Sources, Target, editor_context, editor_frame, item_uses,
};
use mudwright_world::define::{ComponentTypes, EntityKinds};
use mudwright_world::place::{NoBounds, register_world_kinds};

/// A content root in the temporary directory, removed when dropped.
struct Root(PathBuf);

impl Root {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir()
            .join("mudwright-editor-views")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            fs::write(dir.join(file), text).unwrap();
        }
        Self(dir)
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap()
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

fn kinds() -> KindRegistry {
    let mut world = World::new();
    mudwright_world::stream::register_components(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    EntityKinds::new(ComponentTypes::of(&world)).register(&mut kinds);
    kinds
}

const CHARACTERS: &str = "\
[[character]]
id = \"guard\"
name = \"Guard\"
body = \"characters/human\"
notes = \"Writers only: the guard hides the cellar key.\"
items = [{ item = \"sword\" }]

[[character.plans]]
id = \"festival\"
when = \"vars.world.festival\"
periods = [
  { at = \"10:00\", role = \"square\", activity = \"watch\" },
]

[[character.plans]]
id = \"normal\"
periods = [
  { at = \"08:00\", role = \"post\", activity = \"stand_guard\" },
  { at = \"12:00\", role = \"bed\", activity = \"sleep\" },
]
";

const ITEMS: &str = "\
[[item]]
id = \"sword\"
name = \"Sword\"
description = \"A plain sword.\"
mesh = \"items/sword\"
";

const PLACES: &str = "\
[[place]]
id = \"market\"
region = \"town\"

[[place.entities]]
id = \"on_table\"
defines = \"sword\"
position = [1.0, 0.0, 2.0]

[[place.entities]]
id = \"chest\"
position = [0.0, 0.0, 0.0]
items = [{ item = \"sword\", count = 2 }]
";

/// An entry of a file, inspected as the target root's own.
fn inspect(root: &Root, kinds: &KindRegistry, file: &str, kind: &str, id: &str) -> Inspected {
    let parsed = parse_source(file, &root.read(file), kinds);
    let entry = parsed
        .entries
        .into_iter()
        .find(|e| e.kind == kind && e.id == id)
        .unwrap();
    Inspected {
        kind: kind.to_owned(),
        id: id.to_owned(),
        root: Vec::new(),
        schema: kinds.get(kind).unwrap().schema.clone(),
        fields: entry.fields,
        target: Target::Own {
            file: file.to_owned(),
        },
    }
}

/// Runs egui frames over one content root's sources.
struct Harness {
    ctx: egui::Context,
    sources: Sources,
    /// Every file a frame's commits handed to hot reload.
    reloaded: Vec<String>,
}

impl Harness {
    fn new(root: &Path) -> Self {
        Self {
            ctx: editor_context(),
            sources: Sources::new(root),
            reloaded: Vec::new(),
        }
    }

    /// One frame; returns every text it drew.
    fn frame(&mut self, events: Vec<Event>, draw: impl FnMut(&mut Ui, &mut Edits<'_>)) -> String {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 4000.0))),
            events,
            ..RawInput::default()
        };
        let frame = editor_frame(&self.ctx, input, &mut self.sources, draw);
        assert!(frame.errors.is_empty(), "{:?}", frame.errors);
        self.reloaded
            .extend(frame.reload.iter().map(|(file, _)| file.clone()));
        let mut texts = String::new();
        for clipped in &frame.output.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        frame.output.drop_without_applying_deltas();
        texts
    }
}

fn collect_text(shape: &Shape, out: &mut String) {
    match shape {
        Shape::Text(t) => {
            out.push_str(t.galley.text());
            out.push('\n');
        }
        Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_text(s, out)),
        _ => {}
    }
}

fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

/// Drives a character view over the guard.
struct CharacterHarness<'r> {
    h: Harness,
    view: CharacterView,
    root: &'r Root,
    kinds: KindRegistry,
    widgets: FieldWidgets,
}

impl CharacterHarness<'_> {
    fn frame(&mut self, events: Vec<Event>) -> String {
        let guard = inspect(
            self.root,
            &self.kinds,
            "characters.toml",
            "character",
            "guard",
        );
        let (view, widgets) = (&mut self.view, &self.widgets);
        self.h.frame(events, |ui, edits| {
            view.ui(ui, &guard, &[], 24, widgets, edits);
        })
    }

    fn click(&mut self, pos: Pos2, b: PointerButton) {
        self.frame(vec![Event::PointerMoved(pos), button(pos, b, true)]);
        self.frame(vec![button(pos, b, false)]);
    }

    fn at(&self, minutes: u32) -> Pos2 {
        self.view.timeline_pos(minutes).expect("no timeline drawn")
    }

    /// Drags on the timeline from one clock time to another, in minutes.
    fn drag(&mut self, from: u32, to: u32) {
        let (a, b) = (self.at(from), self.at(to));
        self.frame(vec![
            Event::PointerMoved(a),
            button(a, PointerButton::Primary, true),
        ]);
        self.frame(vec![Event::PointerMoved(a + (b - a) * 0.5)]);
        self.frame(vec![Event::PointerMoved(b)]);
        self.frame(vec![button(b, PointerButton::Primary, false)]);
    }
}

fn guard_view(root: &Root, widgets: FieldWidgets) -> CharacterHarness<'_> {
    let mut c = CharacterHarness {
        h: Harness::new(root.path()),
        view: CharacterView::new(BTreeMap::new()),
        root,
        kinds: kinds(),
        widgets,
    };
    c.frame(Vec::new());
    c
}

/// The `at` times of the normal plan, in file order.
fn starts(root: &Root) -> Vec<String> {
    let text = root.read("characters.toml");
    let normal = text.split("id = \"normal\"").nth(1).unwrap();
    normal
        .split("at = \"")
        .skip(1)
        .map(|s| s[..5].to_owned())
        .collect()
}

// req: ENG-EDIT-031
#[test]
fn dragging_a_period_boundary_writes_the_later_periods_start_and_undo_reverts_it() {
    let root = Root::new("drag", &[("characters.toml", CHARACTERS)]);
    let mut c = guard_view(&root, FieldWidgets::new());
    // The timeline opens on the first plan; the normal one is chosen.
    assert_eq!(c.view.plan(), Some("festival"));
    let normal = c.view.plan_rect("normal").unwrap().center();
    c.click(normal, PointerButton::Primary);
    assert_eq!(c.view.plan(), Some("normal"));

    let steps = c.h.sources.undo_len();
    c.drag(12 * 60, 13 * 60);
    assert_eq!(starts(&root), ["08:00", "13:00"]);
    let text = root.read("characters.toml");
    assert!(
        text.contains("  { at = \"13:00\", role = \"bed\", activity = \"sleep\" },\n"),
        "only the start changes, in place:\n{text}"
    );
    assert!(c.h.reloaded.iter().any(|f| f.ends_with("characters.toml")));
    assert_eq!(c.h.sources.undo_len(), steps + 1);
    c.h.sources.undo().unwrap();
    assert_eq!(starts(&root), ["08:00", "12:00"]);
    assert_eq!(root.read("characters.toml"), CHARACTERS);

    // Dragged before 08:00, it stops one snap step after the first period's start.
    c.frame(Vec::new());
    c.drag(12 * 60, 7 * 60);
    assert_eq!(starts(&root), ["08:00", "08:15"]);
    // Drags snap to 15 minutes, and the last period stays inside the day.
    c.frame(Vec::new());
    c.drag(8 * 60 + 15, 14 * 60 + 7);
    assert_eq!(starts(&root), ["08:00", "14:00"]);
    c.frame(Vec::new());
    c.drag(14 * 60, 24 * 60);
    assert_eq!(starts(&root), ["08:00", "23:45"]);
    // The first period's start stays before the second's.
    c.frame(Vec::new());
    c.drag(8 * 60, 23 * 60 + 50);
    assert_eq!(starts(&root), ["23:30", "23:45"]);
}

// req: ENG-EDIT-031
#[test]
fn a_split_adds_a_copy_a_removal_drops_one_and_the_selected_periods_fields_are_edited() {
    let root = Root::new("split", &[("characters.toml", CHARACTERS)]);
    let mut c = guard_view(&root, FieldWidgets::new());
    c.view.show_plan("normal");
    c.frame(Vec::new());

    // A split at a clicked time adds a copy of the period running then, as one commit.
    let steps = c.h.sources.undo_len();
    let at = c.at(16 * 60 + 5);
    c.click(at, PointerButton::Secondary);
    assert_eq!(starts(&root), ["08:00", "12:00", "16:00"]);
    assert_eq!(c.h.sources.undo_len(), steps + 1);
    let text = root.read("characters.toml");
    assert!(
        text.contains(
            "  { at = \"12:00\", role = \"bed\", activity = \"sleep\" },\n  { at = \"16:00\", role = \"bed\", activity = \"sleep\" },\n]"
        ),
        "the list keeps its layout:\n{text}"
    );

    // A click selects a period; its other fields are edited in the inspector.
    let at = c.at(9 * 60);
    c.click(at, PointerButton::Primary);
    assert_eq!(c.view.selected(), Some(0));
    let role: Vec<String> = ["plans", "normal", "periods", "0", "role"]
        .map(str::to_owned)
        .to_vec();
    let field = c
        .view
        .period_fields()
        .control_rect(&role, Control::Value)
        .unwrap()
        .center();
    c.click(field, PointerButton::Primary);
    c.frame(vec![
        Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::COMMAND,
        },
        Event::Text("gate".to_owned()),
    ]);
    c.frame(vec![key(Key::Enter)]);
    let text = root.read("characters.toml");
    assert!(
        text.contains("{ at = \"08:00\", role = \"gate\", activity = \"stand_guard\" }"),
        "{text}"
    );

    // The selected period is removed; a plan's last one can't be.
    let remove = c.view.remove_rect().unwrap().center();
    c.click(remove, PointerButton::Primary);
    assert_eq!(starts(&root), ["12:00", "16:00"]);
    assert_eq!(c.view.selected(), None);
    for _ in 0..2 {
        let at = c.at(13 * 60);
        c.click(at, PointerButton::Primary);
        let remove = c.view.remove_rect().unwrap().center();
        c.click(remove, PointerButton::Primary);
    }
    assert_eq!(starts(&root), ["16:00"]);
}

// req: ENG-ENT-056
#[test]
fn a_characters_notes_appear_in_the_character_view() {
    let root = Root::new("notes", &[("characters.toml", CHARACTERS)]);
    let mut c = guard_view(&root, FieldWidgets::new());
    let drawn = c.frame(Vec::new());
    assert!(
        drawn.contains("Writers only: the guard hides the cellar key."),
        "{drawn}"
    );
    assert!(
        c.view
            .fields()
            .control_rect(&["notes".to_owned()], Control::Value)
            .is_some()
    );
}

/// A widget for players' text that records which fields it draws.
struct Recorder(Arc<Mutex<Vec<String>>>);

impl FieldWidget for Recorder {
    fn ui(&self, ui: &mut Ui, field: &FieldView<'_>) -> Option<ValueKind> {
        self.0.lock().unwrap().push(field.path.join("."));
        ui.label("recorded");
        None
    }
}

// req: ENG-EDIT-021
#[test]
fn a_registered_field_widget_appears_in_the_inspector_the_character_view_and_the_item_view() {
    let root = Root::new(
        "widgets",
        &[("characters.toml", CHARACTERS), ("items.toml", ITEMS)],
    );
    let drawn = Arc::new(Mutex::new(Vec::new()));
    let mut widgets = FieldWidgets::new();
    widgets.register_type(FieldType::PlayerText, Recorder(drawn.clone()));
    let take = || std::mem::take(&mut *drawn.lock().unwrap());

    let mut c = guard_view(&root, widgets.clone());
    assert!(take().contains(&"name".to_owned()));

    let kinds = kinds();
    let sword = inspect(&root, &kinds, "items.toml", "item", "sword");
    let mut inspector = Inspector::new(BTreeMap::new());
    c.h.frame(Vec::new(), |ui, edits| {
        inspector.ui(ui, &sword, &widgets, edits);
    });
    let mut paths = take();
    paths.sort();
    paths.dedup();
    assert_eq!(paths, ["description", "name"]);

    let mut view = ItemView::new(BTreeMap::new());
    c.h.frame(Vec::new(), |ui, edits| {
        view.ui(ui, &sword, &[], &widgets, edits);
    });
    let mut paths = take();
    paths.sort();
    paths.dedup();
    assert_eq!(paths, ["description", "name"]);
}

// req: ENG-EDIT-021
#[test]
fn the_item_view_shows_where_the_target_root_places_and_carries_the_item() {
    let files = [
        ("characters.toml", CHARACTERS),
        ("items.toml", ITEMS),
        ("places.toml", PLACES),
    ];
    let root = Root::new("uses", &files);
    let kinds = kinds();
    let owned: Vec<(String, String)> = files
        .iter()
        .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
        .collect();
    let target = RootFiles {
        name: "game",
        files: &owned,
    };
    let uses = item_uses(&target, &kinds, "sword");
    let listed: Vec<(&str, &str, Option<&str>, &Held)> = uses
        .iter()
        .map(|u| {
            (
                u.file.as_str(),
                u.entry.as_str(),
                u.entity.as_deref(),
                &u.held,
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("characters.toml", "guard", None, &Held::Carried),
            ("places.toml", "market", Some("on_table"), &Held::Placed),
            ("places.toml", "market", Some("chest"), &Held::Carried),
        ]
    );

    let sword = inspect(&root, &kinds, "items.toml", "item", "sword");
    let mut view = ItemView::new(BTreeMap::new());
    let mut h = Harness::new(root.path());
    let shown = h.frame(Vec::new(), |ui, edits| {
        view.ui(ui, &sword, &uses, &FieldWidgets::new(), edits);
    });
    assert!(shown.contains("A plain sword."), "{shown}");
    assert!(
        shown.contains("placed in place `market#on_table`"),
        "{shown}"
    );
    let open = view.use_rect(2).unwrap().center();
    for pressed in [true, false] {
        let mut events = vec![button(open, PointerButton::Primary, pressed)];
        if pressed {
            events.insert(0, Event::PointerMoved(open));
        }
        h.frame(events, |ui, edits| {
            view.ui(ui, &sword, &uses, &FieldWidgets::new(), edits);
        });
    }
    assert_eq!(view.take_opened().as_ref(), Some(&uses[2]));
}
