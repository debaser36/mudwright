use std::cell::RefCell;
use std::sync::Once;

use log::{Level, Log, Metadata, Record};
use mudwright_content::{
    ContentStore, CookFailure, KindRegistry, LogicRegistry, cook_content_mode,
};
use mudwright_ui::{Decl, DrawTexture, Viewport, WidgetId};

use super::*;

/// Every font and image exists except those named `missing`.
struct Assets;

impl ThemeAssets for Assets {
    fn has_font(&self, path: &str) -> bool {
        !path.contains("missing")
    }
    fn has_image(&self, path: &str) -> bool {
        !path.contains("missing")
    }
}

/// No font loads, so text styles fall back to the built-in font.
struct Source;

impl ThemeSource for Source {
    fn font(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn image_size(&self, _: &str) -> Option<[u32; 2]> {
        Some([64, 64])
    }
}

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(theme_kind(Arc::new(Assets)));
    // The world crate's sound event kind; only its entries' IDs matter here.
    kinds.register(ContentKind {
        name: SOUND_EVENT_KIND.to_owned(),
        schema: Schema::default(),
        cook_version: 1,
        check: None,
    });
    kinds
}

const SOUNDS: &str = "[[sound_event]]\nid = \"ui_tick\"\n";

/// A valid theme whose button focus color is `focused` and whose other parts are `extra`.
fn theme(id: &str, focused: &str, extra: &str) -> String {
    let mut text = format!(
        "[[theme]]\nid = \"{id}\"\ncolors = {{ accent = \"{focused}\" }}\nspacings = {{ pad = 8 }}\n\
         \n[theme.text_styles.body]\nfonts = [\"fonts/serif.ttf\"]\nsize = 24\ncolor = \"#e8e0d0\"\n\
         \n[theme.styles.button.default]\n\
         normal = {{ background = \"#3a3a3a\", border = {{ width = \"2\", color = \"accent\" }}, padding = \"pad\", text = \"body\", focus_sound = \"ui_tick\" }}\n\
         focused = {{ background = \"accent\" }}\n\
         \n[theme.styles.panel.framed]\nnormal = {{ image = \"ui/frame.png\", slice = [8, 8, 8, 8] }}\n"
    );
    for kind in WidgetKind::ALL {
        if kind != WidgetKind::Button && !extra.contains(&format!("drop {}", kind.name())) {
            text += &format!(
                "\n[theme.styles.{}.default]\nnormal = {{ text = \"body\" }}\n",
                kind.name()
            );
        }
    }
    text + extra.split("drop").next().unwrap_or("")
}

thread_local! {
    static LOGGED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &Record<'_>) {
        if record.level() <= Level::Error {
            LOGGED.with(|l| l.borrow_mut().push(record.args().to_string()));
        }
    }
    fn flush(&self) {}
}

fn capture_errors() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    LOGGED.with(|l| l.borrow_mut().clear());
}

fn logged() -> Vec<String> {
    LOGGED.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

/// Declares three buttons and returns their IDs and the first fill color drawn in each.
fn frame(ui: &mut Ui) -> (Vec<WidgetId>, Vec<Option<[u8; 4]>>) {
    let mut ids = Vec::new();
    ui.begin_frame(Viewport::new(1920, 1080));
    ui.declare("menu", |s| {
        for _ in 0..3 {
            ids.push(s.button(Decl::new().size(300.0, 60.0)).id);
        }
    });
    ui.end_frame();
    let fills = ids
        .iter()
        .map(|&id| {
            let rect = ui.rect_px("menu", id).unwrap();
            ui.draw_list()
                .quads
                .iter()
                .find(|q| q.rect == rect && q.texture == DrawTexture::None)
                .map(|q| q.color)
        })
        .collect();
    (ids, fills)
}

#[test]
fn a_theme_entry_resolves_its_shared_values_styles_and_images() {
    let (store, errors) = ContentStore::load(
        vec![
            ("sounds.toml".to_owned(), SOUNDS.to_owned()),
            ("theme.toml".to_owned(), theme("main", "#c8963280", "")),
        ],
        &kinds(),
        &LogicRegistry::new(),
    );
    assert!(errors.is_empty(), "{errors:?}");
    let entry = &store.get(THEME_KIND, "main").unwrap().entry;
    let theme = resolve_theme(entry, &mut |_| None, &|_| Some([64, 32]), None);
    let button = theme.style(WidgetKind::Button, None);
    let normal = button.look(WidgetState::Normal);
    // Premultiplied: half of 0xc8 is 100.
    let accent = [100, 75, 25, 128];
    assert_eq!(
        normal.border,
        Some(Border {
            width: 2.0,
            color: accent
        })
    );
    assert_eq!(normal.padding, 8.0);
    assert_eq!(normal.focus_sound.as_deref(), Some("ui_tick"));
    // A state's look takes the normal look's fields it doesn't set.
    let focused = button.look(WidgetState::Focused);
    assert_eq!(focused.background, Background::Color(accent));
    assert_eq!(focused.border, normal.border);
    let framed = theme
        .style(WidgetKind::Panel, Some("framed"))
        .look(WidgetState::Normal);
    assert_eq!(
        framed.background,
        Background::Image {
            image: 0,
            insets: [8.0; 4]
        }
    );
    assert_eq!(theme.images[0].size, [64, 32]);
    assert_eq!(theme.text_styles["body"].color, [232, 224, 208, 255]);
}

// req: ENG-UI-024
#[test]
fn a_theme_missing_a_default_style_or_naming_a_missing_reference_fails_the_cook() {
    let faults = [
        (
            "drop tooltip",
            "the widget kind `tooltip` has no `default` style",
        ),
        (
            "\n[theme.styles.label.title]\nnormal = { text = \"headline\" }\n",
            "names the text style `headline`, which the theme doesn't have",
        ),
        (
            "\n[theme.text_styles.small]\nfonts = [\"fonts/missing.ttf\"]\nsize = 16\n",
            "names the font `fonts/missing.ttf`, which doesn't exist",
        ),
        (
            "\n[theme.styles.panel.boxed]\nnormal = { image = \"ui/missing.png\" }\n",
            "names the image `ui/missing.png`, which doesn't exist",
        ),
        (
            "\n[theme.styles.button.quiet]\nnormal = { activate_sound = \"ui_thud\" }\n",
            "no `sound_event` entry `ui_thud` exists",
        ),
    ];
    for (n, (extra, problem)) in faults.into_iter().enumerate() {
        let root = std::env::temp_dir().join(format!("mudwright-theme-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("sounds.toml"), SOUNDS).unwrap();
        std::fs::write(root.join("theme.toml"), theme("broken", "#c89632", extra)).unwrap();
        let package = root.join("content.mwpk");
        let result = cook_content_mode(&root, &kinds(), &LogicRegistry::new(), &package);
        std::fs::remove_dir_all(&root).unwrap();
        let Err(CookFailure::Invalid(errors)) = result else {
            panic!("{problem}: the cook passed");
        };
        assert_eq!(errors.len(), 1, "{problem}: {errors:?}");
        assert_eq!(errors[0].location.entry(), "broken");
        assert!(
            errors[0].message.contains(problem),
            "{problem}: {}",
            errors[0]
        );
    }
}

// req: ENG-UI-025
#[test]
fn without_a_valid_active_theme_screens_use_the_built_in_theme_and_log_why() {
    let built_in_fill = |ui: &mut Ui| frame(ui).1;
    let mut ui = Ui::new();
    let expected = built_in_fill(&mut ui);
    assert_eq!(expected[0], Some([74, 74, 74, 255]));

    // The game registers no theme.
    capture_errors();
    let mut themes = Themes::new();
    themes.apply(&mut ui, None, None, &Source);
    assert_eq!(ui.theme(), &Theme::built_in(ui.built_in_font()));
    assert!(logged().is_empty());

    // A development build drops the invalid active theme with its error.
    let (store, errors) = ContentStore::load(
        vec![
            ("sounds.toml".to_owned(), SOUNDS.to_owned()),
            (
                "theme.toml".to_owned(),
                theme("main", "#c89632", "drop slider"),
            ),
        ],
        &kinds(),
        &LogicRegistry::new(),
    );
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].location.entry(), "main");
    let entry = store.get(THEME_KIND, "main").map(|c| &c.entry);
    let mut ui = Ui::new();
    themes.apply(&mut ui, Some("main"), entry, &Source);
    assert_eq!(built_in_fill(&mut ui), expected);
    let log = logged();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("`main`") && log[0].contains("built-in theme"));
}

// req: ENG-UI-022
#[test]
fn a_reloaded_theme_applies_from_the_next_frame_with_focus_kept() {
    let kinds = kinds();
    let logic = LogicRegistry::new();
    let (mut store, errors) = ContentStore::load(
        vec![
            ("sounds.toml".to_owned(), SOUNDS.to_owned()),
            ("theme.toml".to_owned(), theme("main", "#c89632", "")),
        ],
        &kinds,
        &logic,
    );
    assert!(errors.is_empty(), "{errors:?}");
    capture_errors();
    let mut ui = Ui::new();
    let mut themes = Themes::new();
    let apply = |themes: &mut Themes, ui: &mut Ui, store: &ContentStore| {
        let entry = store.get(THEME_KIND, "main").map(|c| &c.entry);
        themes.apply(ui, Some("main"), entry, &Source);
    };
    apply(&mut themes, &mut ui, &store);
    let (ids, _) = frame(&mut ui);
    assert!(ui.set_focus("menu", ids[1]));
    assert_eq!(frame(&mut ui).1[1], Some([200, 150, 50, 255]));

    // The theme's source is saved with a new focus color.
    let changed = theme("main", "#3264c8", "");
    let report = store.reload(
        vec![("theme.toml".to_owned(), Some(changed))],
        &kinds,
        &logic,
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    apply(&mut themes, &mut ui, &store);
    let (_, fills) = frame(&mut ui);
    assert_eq!(fills[1], Some([50, 100, 200, 255]));
    assert_eq!(fills[0], Some([58, 58, 58, 255]));
    assert_eq!(ui.focused("menu"), Some(ids[1]));
    // The font that doesn't load is logged once, not again at the reload.
    let log = logged();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("fonts/serif.ttf"));
}
