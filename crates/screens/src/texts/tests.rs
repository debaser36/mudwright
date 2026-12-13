use mudwright_content::{
    DefaultMessages, ENGINE_ROOT, GAME_ROOT, LanguageRules, LanguageTable, MessageFormatter,
    NoValues, Number, PoSource,
};
use mudwright_ui::Ui;

use super::*;

/// The test language's tag; its table prefixes every message with `@`.
const TEST_LANGUAGE: &str = "de";

fn defaults(content: &[(&str, &str)]) -> DefaultMessages {
    let mut defaults = DefaultMessages::new();
    for &(key, text) in SCREEN_TEXTS {
        defaults.insert(ENGINE_ROOT, key, text).unwrap();
    }
    for &(key, text) in content {
        defaults.insert(GAME_ROOT, key, text).unwrap();
        defaults.show_from(key, vec![GAME_ROOT.to_owned()]);
    }
    defaults
}

/// A localizer showing the screens' English messages and `content`'s, the game's text key
/// and message.
pub(crate) fn english(content: &[(&str, &str)]) -> Localizer {
    let formatter = MessageFormatter::new(LanguageRules::new("en"));
    Localizer::new(defaults(content), formatter, false)
}

/// Runs `f` with the screens' English messages.
pub(crate) fn in_english<R>(f: impl FnOnce(ShownTexts<'_>) -> R) -> R {
    let mut localizer = english(&[]);
    let texts = LocalizerTexts::new(&mut localizer, &NoValues);
    f(ShownTexts::new(&texts))
}

fn po(messages: &[(&str, &str)]) -> String {
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut po = format!("msgid \"\"\nmsgstr \"Language: {TEST_LANGUAGE}\\n\"\n");
    for &(key, text) in messages {
        let (k, t) = (quote(key), quote(text));
        po.push_str(&format!(
            "\nmsgctxt \"{k}\"\nmsgid \"{t}\"\nmsgstr \"@{t}\"\n"
        ));
    }
    po
}

/// A localizer showing the test language: every message of the screens and of `content`
/// with `@` before it (ENG-LOC-001's Accept).
pub(crate) fn prefixed(content: &[(&str, &str)]) -> Localizer {
    let mut localizer = english(content);
    let engine = po(SCREEN_TEXTS);
    let game = po(content);
    let files = [
        PoSource {
            path: "lang/de/engine.po",
            text: &engine,
            own: true,
        },
        PoSource {
            path: "lang/de/game.po",
            text: &game,
            own: true,
        },
    ];
    let rules = LanguageRules::new(TEST_LANGUAGE);
    let (table, problems) = LanguageTable::build(rules, &files, localizer.defaults(), &[]);
    assert_eq!(problems, Vec::new());
    localizer.set_language(Some(table));
    localizer
}

/// The texts `screen` shows that lack the test language's prefix, other than `exceptions`:
/// names that aren't messages.
pub(crate) fn unprefixed<'u>(ui: &'u Ui, screen: &str, exceptions: &[&str]) -> Vec<&'u str> {
    let texts = ui.texts(screen);
    assert!(!texts.is_empty(), "{screen} shows no text");
    texts
        .into_iter()
        .filter(|t| !t.starts_with('@') && !exceptions.contains(t))
        .collect()
}

#[test]
fn every_screen_message_parses_and_has_its_own_key() {
    let mut keys: Vec<&str> = SCREEN_TEXTS.iter().map(|(k, _)| *k).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), SCREEN_TEXTS.len());
    assert_eq!(defaults(&[]).len(), SCREEN_TEXTS.len());
}

#[test]
fn without_the_localizer_keys_show_themselves() {
    let t = ShownTexts::keys();
    assert_eq!(t.engine("text.menu_yes"), "text.menu_yes");
    assert_eq!(t.content("item.sword.name"), "item.sword.name");
    assert_eq!(t.either("text.menu_yes"), "text.menu_yes");
}

// req: ENG-LOC-001
#[test]
fn engine_and_content_keys_show_from_their_own_roots() {
    // The game's `text` entry may share a key with an engine string (ENG-LOC, Text keys).
    let mut localizer = english(&[("text.menu_yes", "Aye"), ("text.difficulty", "Difficulty")]);
    let texts = LocalizerTexts::new(&mut localizer, &NoValues);
    let t = ShownTexts::new(&texts);
    assert_eq!(t.engine("text.menu_yes"), "Yes");
    assert_eq!(t.content("text.menu_yes"), "Aye");
    // A key the engine or the game may supply shows from the engine if it has it.
    assert_eq!(t.either("text.menu_yes"), "Yes");
    assert_eq!(t.either("text.difficulty"), "Difficulty");
    let count = [("count", mudwright_content::Arg::Number(Number::Int(1200)))];
    assert_eq!(t.engine_with("text.inventory_count", &count), "1,200");
    let mut prefixed = prefixed(&[("text.difficulty", "Difficulty")]);
    let texts = LocalizerTexts::new(&mut prefixed, &NoValues);
    let t = ShownTexts::new(&texts);
    assert_eq!(t.engine("text.menu_yes"), "@Yes");
    assert_eq!(t.either("text.difficulty"), "@Difficulty");
    assert_eq!(t.engine_with("text.inventory_count", &count), "@1.200");
}

/// Texts a test harness shows screens with: the screens' English messages with content keys
/// shown as themselves, or the test language with content messages.
pub(crate) struct TestTexts {
    localizer: RefCell<Localizer>,
    content: bool,
}

impl TestTexts {
    /// The screens' English messages; content keys show themselves, without errors, for
    /// tests whose content declares no texts.
    pub(crate) fn new() -> Self {
        Self {
            localizer: RefCell::new(english(&[])),
            content: false,
        }
    }

    /// The screens' and `content`'s English messages.
    pub(crate) fn english(content: &[(&str, &str)]) -> Self {
        Self {
            localizer: RefCell::new(english(content)),
            content: true,
        }
    }

    /// The test language, which prefixes every message, the screens' and `content`'s.
    pub(crate) fn prefixed(content: &[(&str, &str)]) -> Self {
        Self {
            localizer: RefCell::new(prefixed(content)),
            content: true,
        }
    }
}

impl Texts for TestTexts {
    fn format(&self, engine: bool, key: &str, passed: &dyn Values, out: &mut String) {
        let mut l = self.localizer.borrow_mut();
        if engine {
            l.format_into(ENGINE_ROOT, key, passed, &NoValues, out);
        } else if self.content {
            l.format_text_into(key, passed, &NoValues, out);
        } else {
            out.push_str(key);
        }
    }

    fn engine_has(&self, key: &str) -> bool {
        let l = self.localizer.borrow();
        l.defaults().get(ENGINE_ROOT, key).is_some()
    }
}

/// The English message of a screen's text key.
pub(crate) fn en(key: &str) -> &'static str {
    SCREEN_TEXTS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, t)| *t)
        .unwrap_or_else(|| panic!("no screen text {key}"))
}

#[test]
fn the_localizers_texts_count_and_time_what_they_format() {
    let mut localizer = english(&[("text.greeting", "Hello")]);
    let texts = LocalizerTexts::new(&mut localizer, &NoValues);
    assert_eq!((texts.spent(), texts.formatted()), (Duration::ZERO, 0));
    let t = ShownTexts::new(&texts);
    assert_eq!(t.engine("text.menu_yes"), "Yes");
    assert_eq!(t.either("text.greeting"), "Hello");
    assert_eq!(texts.formatted(), 2);
    assert!(texts.spent() > Duration::ZERO);
}
