//! The mod list screen over a mod list built as Boot builds it, with its conflicts set as the
//! mod cook reports them.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mudwright_assets::AssetConflict;
use mudwright_content::{
    Conflict, ContentKind, Field, FieldType, Installed, KindRegistry, Layer, LogicRegistry,
    Manifest, ModForm, Scan, Schema, StoredList, StoredMod, validate_stack,
};
use mudwright_core::math::Vec2;
use mudwright_ui::{Ui, Viewport};

use super::*;
use crate::settings::Settings;
use crate::stack::{StateClass, Views};
use crate::texts::tests::{TestTexts, en, unprefixed};

/// Mods `ids`, installed and active in this order, each named `Mod <id>`.
fn mod_list(ids: &[String], game_version: Option<&str>) -> ModList {
    let mods = ids
        .iter()
        .map(|id| Installed {
            location: PathBuf::from(format!("mods/{id}")),
            form: ModForm::Folder,
            manifest: Ok(Manifest {
                id: id.clone(),
                name: format!("Mod {id}"),
                version: "1.2".to_owned(),
                game_version: game_version.map(str::to_owned),
                ..Manifest::default()
            }),
        })
        .collect();
    let scan = Scan {
        mods,
        warnings: Vec::new(),
    };
    let stored = StoredList {
        mods: ids
            .iter()
            .map(|id| StoredMod {
                id: id.clone(),
                active: true,
            })
            .collect(),
    };
    ModList::build(&stored, &scan, false).0
}

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn conflict(entry: &str, path: &str, earlier: &str, later: &str) -> Conflict {
    Conflict {
        kind: "item".to_owned(),
        entry: entry.to_owned(),
        path: path.to_owned(),
        earlier: earlier.to_owned(),
        later: later.to_owned(),
    }
}

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    view: ModListView,
    texts: TestTexts,
}

impl Harness {
    fn new(view: ModListView, texts: TestTexts) -> Self {
        let mut screens = Screens::new();
        register_mod_list_screens(&mut screens, ScreenDecl::modal());
        let mut h = Self {
            screens,
            ui: Ui::new(),
            settings: Settings::new(),
            view,
            texts,
        };
        h.screens.open(MOD_LIST_SCREEN);
        h.frame();
        h.frame();
        h
    }

    fn frame(&mut self) {
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let views = Views::new(&self.settings)
            .with_texts(&self.texts)
            .with_mods(&self.view);
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        self.screens.end_update(StateClass::Paused, false);
    }

    fn text(&self, id: WidgetId) -> Option<&str> {
        let on = |screen| self.ui.text(screen, id);
        on(MOD_LIST_SCREEN).or_else(|| on(MOD_CONFLICTS_SCREEN))
    }

    /// Focuses a widget of the screen holding input focus and confirms it, then a frame.
    fn press(&mut self, id: WidgetId) {
        let holder = self.screens.focus_holder().unwrap().to_owned();
        assert!(self.ui.set_focus(&holder, id), "{id:?} isn't shown");
        self.screens.input(&mut self.ui).confirm();
        self.frame();
        self.frame();
    }

    fn focus(&mut self, id: WidgetId) {
        assert!(self.ui.set_focus(MOD_LIST_SCREEN, id), "{id:?} isn't shown");
        self.frame();
    }
}

fn item_kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![Field::optional("value", FieldType::Int)]),
        cook_version: 1,
        check: None,
    });
    kinds
}

// req: ENG-DATA-033, ENG-MOD-007
#[test]
fn the_mod_list_shows_a_disabled_mod_with_its_errors() {
    // The ENG-DATA-009 test mod: 10 valid entries and 1 invalid, made for game version 0.9.
    let mut text = String::new();
    for i in 0..10 {
        text.push_str(&format!("[[item]]\nid = \"m{i}\"\nvalue = {i}\n"));
    }
    text.push_str("[[item]]\nid = \"broken\"\nvalue = \"lots\"\n");
    let layers = [
        Layer {
            mod_id: None,
            files: vec![("game/items.toml".to_owned(), String::new())],
        },
        Layer {
            mod_id: Some("bad_mod".to_owned()),
            files: vec![("mods/bad_mod/items.toml".to_owned(), text)],
        },
    ];
    let report = validate_stack(&layers, &item_kinds(), &LogicRegistry::new());
    let mut list = mod_list(&ids(&["bad_mod"]), Some("0.9"));
    list.apply_validation(&report.mods);
    let error = report.mods[0].errors[0].to_string();
    let mut h = Harness::new(
        ModListView::new(list, Some("1.0".to_owned())),
        TestTexts::new(),
    );
    let row = |part| h.text(mod_part("bad_mod", part)).map(str::to_owned);
    assert_eq!(row(ModPart::Name).as_deref(), Some("Mod bad_mod"));
    assert_eq!(row(ModPart::Version).as_deref(), Some("1.2"));
    assert_eq!(
        row(ModPart::State).as_deref(),
        Some(en("text.mods_disabled"))
    );
    h.focus(mod_part("bad_mod", ModPart::Name));
    assert_eq!(
        h.text(ModListWidget::DetailState.id()),
        Some(en("text.mods_disabled"))
    );
    // The invalid entry's error, and both versions (ENG-MOD-007).
    assert!(error.contains("broken"), "{error}");
    assert_eq!(h.text(ModListWidget::Error(0).id()), Some(error.as_str()));
    assert_eq!(h.text(ModListWidget::Error(1).id()), None);
    let versions = h.text(ModListWidget::Versions.id()).unwrap();
    assert!(
        versions.contains("0.9") && versions.contains("1.0"),
        "{versions}"
    );
}

// req: ENG-MOD-035, ENG-MOD-014, ENG-LOC-001
#[test]
fn conflicts_are_grouped_by_pair_and_a_pair_opens_its_conflicts() {
    let mut list = mod_list(&ids(&["a", "b", "c"]), None);
    list.set_conflicts(&[
        conflict("sword", "value", "a", "b"),
        conflict("shield", "", "a", "b"),
        conflict("sword", "value", "b", "c"),
    ]);
    // Test mods A and B both replace one game texture (ENG-MOD-014).
    list.set_asset_conflicts(&[AssetConflict {
        path: "textures/rock.png".to_owned(),
        earlier: "a".to_owned(),
        later: "b".to_owned(),
    }]);
    let mut h = Harness::new(ModListView::new(list, None), TestTexts::prefixed(&[]));
    assert_eq!(
        h.text(ModListWidget::Pair(0).id()),
        Some("@Mod a and Mod b")
    );
    assert_eq!(
        h.text(ModListWidget::PairCount(0).id()),
        Some("@3 conflicts")
    );
    assert_eq!(
        h.text(ModListWidget::Pair(1).id()),
        Some("@Mod b and Mod c")
    );
    assert_eq!(
        h.text(ModListWidget::PairCount(1).id()),
        Some("@1 conflict")
    );
    assert_eq!(h.text(ModListWidget::Pair(2).id()), None);
    // Every text is a message, but mod names and versions (ENG-LOC-001).
    let names = ["Mod a", "Mod b", "Mod c", "1.2"];
    assert_eq!(unprefixed(&h.ui, MOD_LIST_SCREEN, &names), [""; 0]);

    h.press(ModListWidget::Pair(0).id());
    assert!(h.screens.is_open(MOD_CONFLICTS_SCREEN));
    let shown: Vec<&str> = (0..5)
        .filter_map(|n| h.text(ModListWidget::Conflict(n).id()))
        .collect();
    assert_eq!(
        shown,
        [
            "@item sword: value",
            "@item shield: the whole entry",
            "@Asset textures/rock.png",
        ]
    );
    assert_eq!(
        h.text(ModListWidget::ConflictsTitle.id()),
        Some("@Mod a and Mod b")
    );
    assert_eq!(unprefixed(&h.ui, MOD_CONFLICTS_SCREEN, &[]), [""; 0]);
    h.press(ModListWidget::ConflictsBack.id());
    assert!(!h.screens.is_open(MOD_CONFLICTS_SCREEN));
    assert!(h.screens.is_open(MOD_LIST_SCREEN));
}

fn p99(mut times: Vec<Duration>) -> Duration {
    times.sort();
    let at = (times.len() * 99).div_ceil(100).max(1) - 1;
    times.get(at).copied().unwrap_or_default()
}

// req: ENG-MOD-035
#[test]
fn two_hundred_mods_and_ten_thousand_conflicts_stay_within_the_ui_budget() {
    let names: Vec<String> = (0..200).map(|i| format!("m{i:03}")).collect();
    let mut list = mod_list(&names, None);
    // 10,000 conflicts: half between the first two mods, the rest spread over each mod and
    // the next, a third of them assets.
    let mut conflicts = Vec::new();
    let mut assets = Vec::new();
    for n in 0..10_000usize {
        let (e, l) = if n < 5_000 {
            (0, 1)
        } else {
            let i = 1 + n % 199;
            (i - 1, i)
        };
        let (earlier, later) = (names[e].clone(), names[l].clone());
        if n % 3 == 0 {
            let path = format!("textures/t{n}.png");
            assets.push(AssetConflict {
                path,
                earlier,
                later,
            });
        } else {
            conflicts.push(conflict(&format!("e{n}"), "value", &earlier, &later));
        }
    }
    list.set_conflicts(&conflicts);
    list.set_asset_conflicts(&assets);
    let view = ModListView::new(list, None);
    let pairs = view.pairs().len();
    assert_eq!(pairs, 199);
    let total: usize = view.pairs().iter().map(ConflictPair::count).sum();
    assert_eq!(total, 10_000);
    let first = view.pairs()[0].count();
    assert_eq!(first, 5_000 + 25);
    let mut h = Harness::new(view, TestTexts::new());
    let count = |n: usize| {
        let c = Arg::Number(Number::Int(n as i64));
        crate::texts::tests::in_english(|t| t.engine_with(COUNT_TEXT, &[("count", c)]))
    };
    assert_eq!(
        h.text(ModListWidget::PairCount(0).id()),
        Some(count(first).as_str())
    );

    // Navigating down the mods, down the pairs, and through the largest pair's conflicts,
    // one step a frame: each frame's UI update is the step's input and the declaration.
    let mut times = Vec::new();
    let mut step = |h: &mut Harness, input: Option<Vec2>| {
        let start = Instant::now();
        if let Some(input) = input {
            h.screens.input(&mut h.ui).navigate(input);
        }
        h.frame();
        times.push(start.elapsed());
    };
    h.focus(mod_part("m000", ModPart::Name));
    for _ in 0..199 {
        step(&mut h, Some(Vec2::NEG_Y));
    }
    let last = mod_part("m199", ModPart::Name);
    assert_eq!(h.ui.focused(MOD_LIST_SCREEN), Some(last));
    h.focus(ModListWidget::Pair(0).id());
    for _ in 0..198 {
        step(&mut h, Some(Vec2::NEG_Y));
    }
    let last = ModListWidget::Pair(198).id();
    assert_eq!(h.ui.focused(MOD_LIST_SCREEN), Some(last));
    let (earlier, later) = (&names[198], &names[199]);
    let text = h.text(last).unwrap();
    assert!(text.contains(earlier.as_str()) && text.contains(later.as_str()));
    for _ in 0..198 {
        step(&mut h, Some(Vec2::Y));
    }
    h.press(ModListWidget::Pair(0).id());
    assert!(h.screens.is_open(MOD_CONFLICTS_SCREEN));
    for _ in 0..1_000 {
        step(&mut h, Some(Vec2::NEG_Y));
    }
    let at = ModListWidget::Conflict(1_000).id();
    assert_eq!(h.ui.focused(MOD_CONFLICTS_SCREEN), Some(at));
    // Each list declares the rows in view and one past each edge.
    let declared = (0..first)
        .filter(|&n| h.text(ModListWidget::Conflict(n).id()).is_some())
        .count();
    assert!(declared <= 18, "{declared} conflicts declared");

    // CI runners and parallel slots share their CPU, so they allow 3 times the bound.
    let shared = std::env::var_os("CI").is_some() || std::env::var_os("MUDWRIGHT_SLOT").is_some();
    let factor = if shared { 3 } else { 1 };
    let measured = p99(times);
    let bound = Duration::from_millis(1);
    eprintln!("the mod list's UI update: 99th percentile {measured:?} (bound {bound:?})");
    assert!(measured <= bound * factor, "{measured:?} over {bound:?}");
}

impl Harness {
    /// Presses a widget, and applies the mod list edits it requested as the facade does.
    fn edit(&mut self, id: WidgetId) {
        self.press(id);
        for request in self.screens.take_menu_requests() {
            if let MenuRequest::EditModList(edit) = request {
                self.view.edit(edit);
            }
        }
        self.frame();
    }

    /// The mods' names in the order shown.
    fn order(&self) -> Vec<String> {
        let mut rows: Vec<(f32, String)> = ["a", "b", "c"]
            .iter()
            .filter_map(|id| {
                let name = mod_part(id, ModPart::Name);
                let rect = self.ui.rect(MOD_LIST_SCREEN, name)?;
                Some((rect.min.y, self.text(name)?.to_owned()))
            })
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        rows.into_iter().map(|(_, name)| name).collect()
    }
}

// req: ENG-UI-040
#[test]
fn turning_a_mod_off_and_moving_another_up_changes_only_the_list_for_the_next_start() {
    let list = mod_list(&ids(&["a", "b", "c"]), None);
    let mut h = Harness::new(ModListView::new(list.clone(), None), TestTexts::new());
    assert_eq!(h.text(ModListWidget::NextStart.id()), None);
    h.edit(mod_part("a", ModPart::Active));
    h.edit(mod_part("c", ModPart::Up));
    // The stored list for the next start: c before b, a off.
    let stored: Vec<(&str, bool)> = h
        .view
        .stored()
        .unwrap()
        .mods
        .iter()
        .map(|m| (m.id.as_str(), m.active))
        .collect();
    assert_eq!(stored, [("a", false), ("c", true), ("b", true)]);
    assert_eq!(h.order(), ["Mod a", "Mod c", "Mod b"]);
    assert_eq!(
        h.text(mod_part("a", ModPart::Active)),
        Some(en("text.mods_off"))
    );
    assert_eq!(
        h.text(ModListWidget::NextStart.id()),
        Some(en("text.mods_next_start"))
    );
    // This run's list is unchanged: every mod still runs, in the order it started with.
    assert_eq!(h.view.list().entries, list.entries);
    for id in ["a", "b", "c"] {
        assert_eq!(
            h.text(mod_part(id, ModPart::State)),
            Some(en("text.mods_running"))
        );
    }
    // Changing it back hides the notice; the ends of the list don't move.
    h.edit(mod_part("a", ModPart::Active));
    h.edit(mod_part("b", ModPart::Up));
    h.edit(mod_part("a", ModPart::Up));
    h.edit(mod_part("c", ModPart::Down));
    assert_eq!(h.order(), ["Mod a", "Mod b", "Mod c"]);
    assert_eq!(h.text(ModListWidget::NextStart.id()), None);
}

// req: ENG-UI-040
#[test]
fn a_run_list_offers_no_changes_to_the_stored_list() {
    let mut list = mod_list(&ids(&["a"]), None);
    list.stored = None;
    let h = Harness::new(ModListView::new(list, None), TestTexts::new());
    assert!(h.text(mod_part("a", ModPart::Name)).is_some());
    assert_eq!(h.text(mod_part("a", ModPart::Active)), None);
    assert_eq!(h.text(mod_part("a", ModPart::Up)), None);
}

// req: ENG-MOD-002
#[test]
fn a_mod_without_a_manifest_and_one_with_an_invalid_id_are_broken_and_cannot_be_turned_on() {
    let scan = mudwright_content::scan_mod_dirs(&[fixture_mods()], &[]);
    let stored = StoredList {
        mods: vec![StoredMod {
            id: "a".to_owned(),
            active: true,
        }],
    };
    let list = ModList::build(&stored, &scan, false).0;
    let mut h = Harness::new(ModListView::new(list, None), TestTexts::new());
    for name in ["no_manifest", "bad_id"] {
        let row = fixture_mods().join(name).to_string_lossy().into_owned();
        assert_eq!(
            h.text(mod_part(&row, ModPart::State)),
            Some(en("text.mods_broken")),
            "{name}"
        );
        assert_eq!(h.text(mod_part(&row, ModPart::Active)), None, "{name}");
        h.focus(mod_part(&row, ModPart::Name));
        let error = h.text(ModListWidget::Error(0).id()).unwrap();
        assert!(
            error.contains("manifest") || error.contains("mod.toml"),
            "{error}"
        );
    }
    assert_eq!(
        h.text(mod_part("a", ModPart::Active)),
        Some(en("text.mods_on"))
    );
    std::fs::remove_dir_all(fixture_mods()).unwrap();
}

/// A mods folder with mod `a`, a mod without `mod.toml`, and one whose ID is `Game!`.
fn fixture_mods() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mudwright-broken-mods-{}", std::process::id()));
    let write = |name: &str, manifest: Option<&str>| {
        let root = dir.join(name);
        std::fs::create_dir_all(&root).unwrap();
        if let Some(text) = manifest {
            std::fs::write(root.join("mod.toml"), text).unwrap();
        }
    };
    write("a", Some("id = \"a\"\nname = \"Mod a\"\nversion = \"1\"\n"));
    write("no_manifest", None);
    write(
        "bad_id",
        Some("id = \"Game!\"\nname = \"Bad\"\nversion = \"1\"\n"),
    );
    dir
}
