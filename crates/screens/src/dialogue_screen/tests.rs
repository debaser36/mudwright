//! The dialogue screen over a world running a conversation, in a state that runs no ticks:
//! each frame routes the keys pressed, declares the screens, follows the conversation, applies
//! the UI commands, and steps the runtime at the end of the UI update (ENG-DLG, Running a
//! conversation).

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{KindRegistry, LogicRegistry, RunValue, validate};
use mudwright_core::math::Vec3;
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{ScheduleBuilder, Transform, World};
use mudwright_platform::{
    Binding, Bindings, DeviceEvent, EnabledSets, InputMapper, Keycode, Scancode, Slot,
};
use mudwright_ui::{Ui, Viewport};
use mudwright_world::dialogue::{
    DialogueSettings, DialogueTable, register_conversations, register_dialogue_logic,
    set_dialogues, start_conversation, step_conversation_ui,
};
use mudwright_world::effects::SharedLogic;
use mudwright_world::{
    AreaTable, ComponentTypes, EffectQueue, EntityKinds, GlobalValue, LogicFns, NoBounds,
    WorldVars, apply_ui_commands, queue_ui_commands, register_components, register_entity_logic,
    register_message_global, register_world_kinds,
};

use super::*;
use crate::menu::{MenuActions, NavRepeat};
use crate::settings::Settings;
use crate::stack::{StateClass, Views};
use crate::texts::tests::{TestTexts, en, unprefixed};
use std::time::Duration;

const PLAYER: u64 = 1;
/// The game's leave text.
const LEAVE: &str = "text.leave";
/// The variable the `player_gender` message global reads.
const FEMININE: &str = "vars.player.feminine";

const PEOPLE: &str = r#"
[[region]]
id = "vale"

[[character]]
id = "smith"
name = "Smith"
body = "bodies/smith"
"#;

/// An opening topic of 4 lines and a group of 3 choices, the third disabled when `shown` is
/// asked for, and a repeatable topic.
const TALK: &str = r#"dialogue talk
topic greet for smith
  opening
  menu "Greet"
  speaker: One.
  player: Two.
  choice "Left"
    speaker: Went left.
  choice "Middle"
    speaker: Went middle.
  choice "Locked"
    when false
    shown
    speaker: Never.
  speaker: Four.
topic more for smith
  repeatable
  menu "More"
  speaker: More.
"#;

/// The SDL scancode of a digit key on the main row, 1 to 9.
fn digit(n: u16) -> Scancode {
    Scancode(29 + n)
}

const L: Scancode = Scancode(15);

fn key(scancode: Scancode, c: char) -> [DeviceEvent; 2] {
    let event = |down| DeviceEvent::Key {
        scancode,
        keycode: Keycode::from_char(c),
        down,
        repeat: false,
    };
    [event(true), event(false)]
}

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    world: World,
    mapper: InputMapper,
    menu: MenuActions,
    actions: DialogueActions,
    smith: u64,
    /// The names of the UI commands issued, by frame.
    issued: Vec<Vec<String>>,
    texts: TestTexts,
}

impl Harness {
    /// The smith 1 m from the player, with keys 1 to 9 on the number actions, Space on skip,
    /// L on log, Return on confirm, and Escape on back.
    fn new() -> Self {
        Self::with(TALK)
    }

    /// The same with `talk` as the dialogue source.
    fn with(talk: &str) -> Self {
        let mut world = World::new();
        register_components(&mut world);
        let mut schedule = ScheduleBuilder::new();
        let dialogue = DialogueSettings {
            leave_text: Some(LEAVE.to_owned()),
            ..DialogueSettings::default()
        };
        register_conversations(&mut world, &mut schedule, dialogue);
        world.end_startup();
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let entity_kinds = EntityKinds::new(ComponentTypes::of(&world));
        entity_kinds.register(&mut kinds);
        let mut logic = LogicRegistry::new();
        let mut fns = LogicFns::default();
        register_dialogue_logic(&mut logic, &mut fns);
        register_entity_logic(&mut logic, &mut fns, &["character".to_owned()]);
        register_message_global(&mut logic, &mut fns, "player_gender", |w| {
            let vars = w.try_resource::<WorldVars>()?;
            let feminine = vars.0.get(FEMININE) == Some(&RunValue::Bool(true));
            let name = if feminine { "feminine" } else { "masculine" };
            Some(GlobalValue::Name(name.to_owned()))
        });
        let files = [
            ("people.toml".to_owned(), PEOPLE.to_owned()),
            ("talk.dlg".to_owned(), talk.to_owned()),
        ];
        let v = validate(&files, &kinds, &logic);
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let mut s = Streaming::new(AreaTable::default(), BTreeSet::new());
        s.set_definitions(Arc::new(entity_kinds.definitions(v.entries.values())));
        s.spawn_player(&mut world, PLAYER, Transform::default());
        let mut next = 100;
        let mut ids = || {
            next += 1;
            next - 1
        };
        let entry = EntryRef {
            kind: "character".to_owned(),
            id: "smith".to_owned(),
        };
        let at = Transform::from_translation(Vec3::new(1.0, 0.0, 0.0));
        let (smith, _) = s.spawn_defined(&mut world, &mut ids, &entry, at).unwrap();
        world.insert_resource(s);
        world.insert_resource(EffectQueue::default());
        world.insert_resource(WorldVars::default());
        world.insert_resource(SharedLogic(Rc::new(fns)));
        set_dialogues(&world, Arc::new(DialogueTable::of(v.entries.values())));

        let mut registry = mudwright_platform::ActionRegistry::new();
        let menu = MenuActions::register(&mut registry);
        let actions = DialogueActions::register(&mut registry);
        let mut b = Bindings::new(&registry);
        let mut bind =
            |action, scancode| b.set(action, Slot::Primary, Some(Binding::key(scancode)));
        bind(menu.confirm, Scancode::RETURN);
        bind(menu.back, Scancode::ESCAPE);
        for (n, &action) in actions.choices.iter().enumerate() {
            bind(action, digit(n as u16 + 1));
        }
        bind(actions.skip, Scancode::SPACE);
        bind(actions.log, L);
        let mut mapper = InputMapper::new(registry);
        mapper.set_bindings(b).unwrap();
        let mut screens = Screens::new();
        let decl = ScreenDecl::modal().sets(vec![menu.set, actions.set]);
        register_dialogue_screen(&mut screens, decl, actions);
        Self {
            texts: TestTexts::new(),
            screens,
            ui: Ui::new(),
            settings: Settings::new(),
            world,
            mapper,
            menu,
            actions,
            smith,
            issued: Vec::new(),
        }
    }

    /// Starts a conversation with the smith, then runs frames until its screen takes input.
    fn talk(&mut self) {
        let mut changes = Vec::new();
        assert!(start_conversation(&self.world, self.smith, &mut |f| {
            changes.push(f);
        }));
        for f in changes {
            f(&mut self.world);
        }
        for _ in 0..3 {
            self.frame(&[]);
        }
    }

    /// One frame in Paused: step 1's keys, step 4, the UI commands applied, and the
    /// runtime's step at the end of the UI update.
    fn frame(&mut self, events: &[DeviceEvent]) {
        for e in events {
            self.mapper.handle(e);
        }
        let mut input = self.screens.input(&mut self.ui);
        self.menu.route(
            &mut NavRepeat::default(),
            Duration::ZERO,
            &mut self.mapper,
            &mut input,
        );
        self.actions.route(&mut self.mapper, &mut input);
        self.mapper.route();
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let views = Views::new(&self.settings)
            .with_texts(&self.texts)
            .with_world(&self.world);
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        follow_conversation(&mut self.screens, Some(&self.world));
        self.screens.end_update(StateClass::Paused, false);
        let commands = self.screens.take_commands();
        self.issued
            .push(commands.iter().map(|c| c.name().to_owned()).collect());
        queue_ui_commands(&mut self.world, commands);
        apply_ui_commands(&mut self.world);
        step_conversation_ui(&mut self.world);
        let sets = self.screens.sets();
        self.mapper.enable(&EnabledSets {
            screens: sets.screens,
            state: Vec::new(),
        });
    }

    fn text(&self, id: WidgetId) -> Option<&str> {
        self.ui.text(DIALOGUE_SCREEN, id)
    }

    fn line(&self) -> Option<&str> {
        self.text(DialogueWidget::Line.id())
    }

    fn options(&self) -> Vec<&str> {
        (0..).map_while(|i| self.text(dialogue_option(i))).collect()
    }

    /// Confirms the focused widget with Return.
    fn confirm(&mut self) {
        self.frame(&key(Scancode::RETURN, '\r'));
    }

    /// The commands the latest frame issued.
    fn last_issued(&self) -> &[String] {
        self.issued.last().map(Vec::as_slice).unwrap_or_default()
    }

    /// The conversation log as shown: each entry's speaker name, if any, and text.
    fn log(&self) -> Vec<(Option<&str>, &str)> {
        (0..)
            .map_while(|n| {
                let text = self.text(dialogue_log_text(n))?;
                Some((self.text(dialogue_log_name(n)), text))
            })
            .collect()
    }
}

// req: ENG-UI-035
#[test]
fn a_number_key_picks_the_choice_of_that_number() {
    let mut h = Harness::new();
    h.talk();
    assert!(h.screens.is_open(DIALOGUE_SCREEN));
    assert_eq!(h.line(), Some("One."));
    assert_eq!(
        h.text(DialogueWidget::Speaker.id()),
        Some("character.smith.name")
    );
    // Confirm advances a line that waits: the continue button has the focus. The screen
    // shows the runtime's next step from the next frame.
    h.confirm();
    assert_eq!(h.last_issued(), ["advance"]);
    h.frame(&[]);
    assert_eq!(h.line(), Some("Two."));
    assert_eq!(h.text(DialogueWidget::Speaker.id()), Some(en(PLAYER_TEXT)));
    h.confirm();
    h.frame(&[]);
    assert_eq!(h.options(), ["1. Left", "2. Middle", "3. Locked"]);

    // 4 and the disabled third choice's 3 pick nothing; 2 issues the pick of the second.
    h.frame(&key(digit(4), '4'));
    h.frame(&key(digit(3), '3'));
    assert!(h.issued[h.issued.len() - 2..].iter().all(Vec::is_empty));
    assert_eq!(h.options().len(), 3);
    h.frame(&key(digit(2), '2'));
    assert_eq!(h.last_issued(), ["pick"]);
    h.frame(&[]);
    assert_eq!(h.line(), Some("Went middle."));
}

// req: ENG-UI-036
#[test]
fn the_log_shows_this_conversations_lines_and_picks_and_the_next_one_starts_empty() {
    let mut h = Harness::new();
    h.talk();
    h.confirm();
    h.confirm();
    h.frame(&[]);
    h.frame(&key(digit(1), '1'));
    h.frame(&[]);
    assert_eq!(h.line(), Some("Went left."));
    h.confirm();
    h.frame(&[]);
    assert_eq!(h.line(), Some("Four."));
    // The skip action ends the line at once.
    h.frame(&key(Scancode::SPACE, ' '));
    assert_eq!(h.last_issued(), ["skip"]);
    h.frame(&[]);
    assert_eq!(h.options(), ["1. More", "2. text.leave"]);

    // The log action opens the log: 4 lines and 1 choice, in order; back closes it.
    assert!(h.log().is_empty());
    h.frame(&key(L, 'l'));
    h.frame(&[]);
    let smith = Some("character.smith.name");
    assert_eq!(
        h.log(),
        [
            (smith, "One."),
            (Some(en(PLAYER_TEXT)), "Two."),
            (None, "Left"),
            (smith, "Went left."),
            (smith, "Four."),
        ]
    );
    h.frame(&key(Scancode::ESCAPE, '\u{1b}'));
    h.frame(&[]);
    assert!(h.log().is_empty());
    assert!(h.screens.is_open(DIALOGUE_SCREEN), "back doesn't leave");

    // The leave choice ends the conversation, and the screen closes.
    h.frame(&key(digit(2), '2'));
    h.frame(&[]);
    assert!(!h.screens.is_open(DIALOGUE_SCREEN));

    // A second conversation's log starts empty.
    h.talk();
    assert_eq!(h.options(), ["1. More", "2. text.leave"]);
    h.frame(&key(L, 'l'));
    h.frame(&[]);
    assert!(h.log().is_empty());
    h.frame(&key(digit(1), '1'));
    h.frame(&[]);
    assert_eq!(h.log(), [(None, "More"), (smith, "More.")]);
}

/// An opening topic of an unvoiced line and a voiced one.
const VOICED: &str = r#"dialogue talk
topic greet for smith
  opening
  menu "Greet"
  speaker: Unvoiced. #line:uuuuu1
  speaker: Voiced. #line:vvvvv1
"#;

#[test]
fn with_conversation_subtitles_off_only_a_line_without_a_clip_shows_its_text() {
    let mut h = Harness::with(VOICED);
    h.texts = TestTexts::english(&[("uuuuu1", "Unvoiced."), ("vvvvv1", "Voiced.")]);
    h.world
        .insert_resource(mudwright_world::dialogue::VoiceClips::from_lengths(
            Box::new(|tag| (tag == "vvvvv1").then(|| std::time::Duration::from_secs(4))),
        ));
    crate::subtitle_screen::register_subtitle_settings(&mut h.settings).unwrap();
    let off = crate::settings::SettingValue::Toggle(false);
    let set = |h: &mut Harness, name| h.settings.set(&mut (), name, off.clone()).unwrap();
    set(&mut h, crate::CONVERSATION_SUBTITLES);
    h.talk();
    assert_eq!(h.line(), Some("Unvoiced."));
    let speaker = DialogueWidget::Speaker.id();
    assert_eq!(h.text(speaker), Some("character.smith.name"));
    h.confirm();
    h.frame(&[]);
    assert_eq!(h.line(), None);
    assert_eq!(h.text(speaker), Some("character.smith.name"));
    assert_eq!(
        h.text(DialogueWidget::Continue.id()),
        Some(en(CONTINUE_TEXT))
    );

    // Without speaker names, the name goes too.
    set(&mut h, crate::SPEAKER_NAMES);
    h.frame(&[]);
    assert_eq!(h.text(speaker), None);
}

/// The dialogue of [`TALK`] with every line, choice, and topic tagged.
const TAGGED: &str = r#"dialogue talk
topic greet for smith
  opening
  menu "Greet" #line:ttttt1
  speaker: One. #line:ttttt2
  player: Two. #line:ttttt3
  choice "Left" #line:ttttt4
    speaker: Went left. #line:ttttt5
  choice "Middle" #line:ttttt6
    speaker: Went middle. #line:ttttt7
  speaker: Four. #line:ttttt8
topic more for smith
  repeatable
  menu "More" #line:ttttt9
  speaker: More. #line:tttt10
"#;

/// The messages of [`TAGGED`], the smith's name, and the leave text, by text key.
const TAGGED_TEXTS: &[(&str, &str)] = &[
    ("ttttt1", "Greet"),
    ("ttttt2", "One."),
    ("ttttt3", "Two."),
    ("ttttt4", "Left"),
    ("ttttt5", "Went left."),
    ("ttttt6", "Middle"),
    ("ttttt7", "Went middle."),
    ("ttttt8", "Four."),
    ("ttttt9", "More"),
    ("tttt10", "More."),
    ("character.smith.name", "Smith"),
    (LEAVE, "Goodbye."),
];

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_the_dialogue_screen_shows_only_messages() {
    let mut h = Harness::with(TAGGED);
    h.texts = TestTexts::prefixed(TAGGED_TEXTS);
    h.talk();
    assert_eq!(h.line(), Some("@One."));
    assert_eq!(unprefixed(&h.ui, DIALOGUE_SCREEN, &[]), [""; 0]);
    h.confirm();
    h.frame(&[]);
    assert_eq!(h.line(), Some("@Two."));
    assert_eq!(h.text(DialogueWidget::Speaker.id()), Some("@You"));
    assert_eq!(unprefixed(&h.ui, DIALOGUE_SCREEN, &[]), [""; 0]);
    h.confirm();
    h.frame(&[]);
    assert_eq!(h.options(), ["@1. @Left", "@2. @Middle"]);
    assert_eq!(unprefixed(&h.ui, DIALOGUE_SCREEN, &[]), [""; 0]);
    h.frame(&key(digit(1), '1'));
    h.frame(&[]);
    assert_eq!(h.line(), Some("@Went left."));
    // The log: the lines and the pick.
    h.frame(&key(L, 'l'));
    h.frame(&[]);
    assert_eq!(h.log().len(), 4);
    assert_eq!(unprefixed(&h.ui, DIALOGUE_SCREEN, &[]), [""; 0]);
    // The topic menu with the leave text.
    h.frame(&key(L, 'l'));
    h.confirm();
    h.frame(&[]);
    h.confirm();
    h.frame(&[]);
    assert_eq!(h.options(), ["@1. @More", "@2. @Goodbye."]);
    assert_eq!(unprefixed(&h.ui, DIALOGUE_SCREEN, &[]), [""; 0]);
}

/// A line that selects on the `player_gender` message global, then a plain one.
const GREET: &str = r#"dialogue talk
topic greet for smith
  opening
  menu "Greet" #line:ggggg1
  speaker: {player_gender, select, feminine {Welcome, sister.} other {Welcome, brother.}} #line:ggggg2
  speaker: Well met. #line:ggggg3
"#;

fn set_feminine(h: &Harness, feminine: bool) {
    let mut vars = h.world.resource_mut::<WorldVars>();
    vars.0.insert(FEMININE.to_owned(), RunValue::Bool(feminine));
}

// req: ENG-LOC-007
#[test]
fn a_line_selecting_on_a_message_global_shows_the_form_for_its_value_when_it_started() {
    let line = GREET.lines().nth(4).unwrap();
    let message = line
        .trim_start_matches("  speaker: ")
        .trim_end_matches(" #line:ggggg2");
    let texts = [
        ("ggggg1", "Greet"),
        ("ggggg2", message),
        ("ggggg3", "Well met."),
    ];
    for (feminine, form) in [(true, "Welcome, sister."), (false, "Welcome, brother.")] {
        let mut h = Harness::with(GREET);
        h.texts = TestTexts::english(&texts);
        set_feminine(&h, feminine);
        h.talk();
        assert_eq!(h.line(), Some(form));
        // A global that changes while the line shows doesn't change it, nor its log entry.
        set_feminine(&h, !feminine);
        h.frame(&[]);
        assert_eq!(h.line(), Some(form));
        h.frame(&key(L, 'l'));
        h.frame(&[]);
        assert_eq!(h.log()[0].1, form);
    }
}

// req: ENG-LOC-019
#[test]
fn without_the_german_voice_package_a_german_line_shows_its_subtitle_without_a_clip() {
    let mut h = Harness::with(TAGGED);
    // German text and voices, whose package is missing: no line has a clip.
    h.texts = TestTexts::prefixed(TAGGED_TEXTS);
    h.world
        .insert_resource(mudwright_world::dialogue::VoiceClips::from_lengths(
            Box::new(|_| None),
        ));
    crate::subtitle_screen::register_subtitle_settings(&mut h.settings).unwrap();
    let off = crate::settings::SettingValue::Toggle(false);
    h.settings
        .set(&mut (), crate::CONVERSATION_SUBTITLES, off)
        .unwrap();
    h.talk();
    assert!(!mudwright_world::dialogue::line_has_clip(&h.world));
    // Even with conversation subtitles off, the line without a clip shows its German text.
    assert_eq!(h.line(), Some("@One."));
}
