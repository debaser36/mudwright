//! The subtitle overlay over a world of NPCs that bark, seen by a camera at the origin
//! looking down -Z: each frame runs the barks' pre-tick step and declares the screens.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{KindRegistry, LogicRegistry, validate};
use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_ui::{Ui, Viewport};
use mudwright_world::dialogue::{
    DialogueSettings, DialogueTable, register_conversations, register_dialogue_logic, say,
    set_dialogues,
};
use mudwright_world::effects::SharedLogic;
use mudwright_world::{
    AreaTable, ComponentTypes, EffectQueue, EntityKinds, LogicFns, NoBounds, register_components,
    register_entity_logic, register_world_kinds,
};

use super::*;
use crate::settings::{SettingValue, Settings};
use crate::stack::{StateClass, Views};
use crate::texts::tests::{TestTexts, unprefixed};

const PLAYER: u64 = 1;

const PEOPLE: &str = r#"
[[region]]
id = "vale"

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"
"#;

const BARKS: &str = r#"dialogue bk
node call
  speaker: Halt there. #line:hhhhh1
"#;

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    world: World,
    schedule: Schedule,
    camera: ViewCamera,
    next: u64,
    /// The messages shown; without them, the keys.
    texts: Option<TestTexts>,
}

impl Harness {
    /// A world with the player and no NPCs, the subtitle settings at their defaults, and the
    /// overlay with a bark subtitle distance of 15 m.
    fn new() -> Self {
        let mut world = World::new();
        register_components(&mut world);
        let mut builder = ScheduleBuilder::new();
        let dialogue = DialogueSettings {
            leave_text: Some("Goodbye.".to_owned()),
            ..DialogueSettings::default()
        };
        register_conversations(&mut world, &mut builder, dialogue);
        world.end_startup();
        let schedule = builder.build(&mut world);
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let entity_kinds = EntityKinds::new(ComponentTypes::of(&world));
        entity_kinds.register(&mut kinds);
        let mut logic = LogicRegistry::new();
        let mut fns = LogicFns::default();
        register_dialogue_logic(&mut logic, &mut fns);
        register_entity_logic(&mut logic, &mut fns, &["character".to_owned()]);
        let files = [
            ("people.toml".to_owned(), PEOPLE.to_owned()),
            ("barks.dlg".to_owned(), BARKS.to_owned()),
        ];
        let v = validate(&files, &kinds, &logic);
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let mut s = Streaming::new(AreaTable::default(), BTreeSet::new());
        s.set_definitions(Arc::new(entity_kinds.definitions(v.entries.values())));
        s.spawn_player(&mut world, PLAYER, Transform::default());
        world.insert_resource(s);
        world.insert_resource(EffectQueue::default());
        world.insert_resource(SharedLogic(Rc::new(fns)));
        set_dialogues(&world, Arc::new(DialogueTable::of(v.entries.values())));

        let mut settings = Settings::new();
        register_subtitle_settings(&mut settings).unwrap();
        let mut screens = Screens::new();
        register_subtitle_screen(
            &mut screens,
            SubtitleSetup {
                bark_distance: 15.0,
            },
        );
        screens.set_state(&[], false, false);
        Self {
            screens,
            ui: Ui::new(),
            settings,
            world,
            schedule,
            camera: ViewCamera {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            },
            next: 100,
            texts: None,
        }
    }

    /// Spawns a guard at `at` and returns its persistent ID.
    fn guard(&mut self, at: Vec3) -> u64 {
        let entry = EntryRef {
            kind: "character".to_owned(),
            id: "guard".to_owned(),
        };
        let next = &mut self.next;
        let mut ids = || {
            *next += 1;
            *next - 1
        };
        let mut s = self.world.remove_resource::<Streaming>().unwrap();
        let at = Transform::from_translation(at);
        let (id, _) = s
            .spawn_defined(&mut self.world, &mut ids, &entry, at)
            .unwrap();
        self.world.insert_resource(s);
        id
    }

    /// Starts a guard's bark, as the `say` effect does.
    fn bark(&mut self, guard: u64) {
        let mut changes = Vec::new();
        assert!(say(&self.world, guard, "bk", "call", &mut |f| changes.push(f)));
        for f in changes {
            f(&mut self.world);
        }
    }

    /// A frame: the barks' pre-tick step, then step 4.
    fn frame(&mut self) {
        self.schedule.run_phase(&mut self.world, Phase::PreTick);
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let mut views = Views::new(&self.settings)
            .with_world(&self.world)
            .with_camera(self.camera);
        if let Some(texts) = &self.texts {
            views = views.with_texts(texts);
        }
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        self.screens.end_update(StateClass::Play, false);
    }

    fn set(&mut self, name: &str, value: SettingValue) {
        self.settings.set(&mut (), name, value).unwrap();
    }

    /// The guards whose subtitles show, from the top down.
    fn shown(&self, guards: &[u64]) -> Vec<u64> {
        let mut shown: Vec<(f32, u64)> = guards
            .iter()
            .filter_map(|&g| {
                let rect = self.ui.rect(SUBTITLE_SCREEN, subtitle_widget(g))?;
                Some((rect.min.y, g))
            })
            .collect();
        shown.sort_by(|a, b| a.0.total_cmp(&b.0));
        shown.into_iter().map(|(_, g)| g).collect()
    }
}

// req: ENG-UI-041
#[test]
fn a_bark_subtitle_shows_only_within_the_distance_and_in_front_of_the_camera() {
    let mut h = Harness::new();
    let near = h.guard(Vec3::new(0.0, 0.0, -10.0));
    let far = h.guard(Vec3::new(0.0, 0.0, -20.0));
    let behind = h.guard(Vec3::new(0.0, 0.0, 10.0));
    for g in [near, far, behind] {
        h.bark(g);
    }
    for _ in 0..3 {
        h.frame();
        assert_eq!(h.shown(&[near, far, behind]), [near]);
    }
    assert_eq!(
        h.ui.text(SUBTITLE_SCREEN, subtitle_line(near)),
        Some("Halt there.")
    );
    assert_eq!(
        h.ui.text(SUBTITLE_SCREEN, subtitle_name(near)),
        Some("character.guard.name")
    );

    // Turned around, the camera sees the one behind it instead.
    h.camera.rotation = Quat::from_rotation_y(std::f32::consts::PI);
    h.frame();
    assert_eq!(h.shown(&[near, far, behind]), [behind]);
    // Turned sideways, the near one is at 90°, not below it.
    h.camera.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    h.frame();
    assert_eq!(h.shown(&[near, far, behind]), Vec::<u64>::new());
}

// req: ENG-UI-041
#[test]
fn a_fourth_bark_at_once_removes_the_oldest_of_the_three_shown() {
    let mut h = Harness::new();
    let guards: Vec<u64> = [-3.0, -1.0, 1.0, 3.0]
        .into_iter()
        .map(|x| h.guard(Vec3::new(x, 0.0, -10.0)))
        .collect();
    // Three barks one frame apart stack, the newest at the bottom.
    for &g in &guards[..3] {
        h.bark(g);
        h.frame();
    }
    assert_eq!(h.shown(&guards), guards[..3]);
    h.bark(guards[3]);
    for _ in 0..3 {
        h.frame();
        assert_eq!(h.shown(&guards), guards[1..]);
    }
}

#[test]
fn several_barks_starting_in_one_frame_stack_by_speaker_and_keep_three() {
    let mut h = Harness::new();
    let guards: Vec<u64> = [-3.0, -1.0, 1.0, 3.0]
        .into_iter()
        .map(|x| h.guard(Vec3::new(x, 0.0, -10.0)))
        .collect();
    for &g in guards.iter().rev() {
        h.bark(g);
    }
    h.frame();
    assert_eq!(h.shown(&guards), guards[1..]);
}

#[test]
fn a_subtitle_that_leaves_the_view_and_comes_back_shows_as_the_newest() {
    let mut h = Harness::new();
    let guards: Vec<u64> = [-1.0, 1.0]
        .into_iter()
        .map(|x| h.guard(Vec3::new(x, 0.0, -10.0)))
        .collect();
    h.bark(guards[0]);
    h.frame();
    h.bark(guards[1]);
    h.frame();
    assert_eq!(h.shown(&guards), guards);
    h.camera.position = Vec3::new(0.0, 0.0, -30.0);
    h.frame();
    assert_eq!(h.shown(&guards), Vec::<u64>::new());
    h.camera.position = Vec3::ZERO;
    h.frame();
    // Both come back in the same frame, ordered by speaker.
    assert_eq!(h.shown(&guards), guards);
}

#[test]
fn the_subtitle_settings_hide_barks_and_names_and_set_size_and_backing() {
    let mut h = Harness::new();
    let guard = h.guard(Vec3::new(0.0, 0.0, -5.0));
    h.bark(guard);
    h.frame();
    let height = |h: &Harness| {
        h.ui.rect(SUBTITLE_SCREEN, subtitle_line(guard))
            .unwrap()
            .size()
            .y
    };
    let medium = height(&h);
    assert!((medium - 36.0 * 1.2).abs() < 1.0, "{medium}");
    // The backing is the subtitle's whole rectangle in black at half opacity.
    let backing =
        h.ui.rect_px(SUBTITLE_SCREEN, subtitle_backing(guard))
            .unwrap();
    let whole =
        h.ui.rect_px(SUBTITLE_SCREEN, subtitle_widget(guard))
            .unwrap();
    assert_eq!(backing, whole);
    let color = |h: &Harness| {
        let rect =
            h.ui.rect_px(SUBTITLE_SCREEN, subtitle_backing(guard))
                .unwrap();
        h.ui.draw_list()
            .quads
            .iter()
            .find(|q| {
                // Quads are snapped to whole pixels.
                (q.rect.min - rect.min).abs().max_element() <= 0.5
                    && (q.rect.max - rect.max).abs().max_element() <= 0.5
            })
            .map(|q| q.color)
    };
    assert_eq!(color(&h), Some([0, 0, 0, 128]));

    h.set(SUBTITLE_SIZE, SettingValue::Choice("large".to_owned()));
    h.set(SUBTITLE_BACKGROUND, SettingValue::Decimal(0.25));
    h.frame();
    let large = height(&h);
    assert!((large - 46.0 * 1.2).abs() < 1.0, "{large}");
    assert_eq!(color(&h), Some([0, 0, 0, 64]));

    h.set(SPEAKER_NAMES, SettingValue::Toggle(false));
    h.frame();
    assert!(h.ui.rect(SUBTITLE_SCREEN, subtitle_name(guard)).is_none());
    assert!(h.ui.rect(SUBTITLE_SCREEN, subtitle_line(guard)).is_some());

    h.set(BARK_SUBTITLES, SettingValue::Toggle(false));
    h.frame();
    assert_eq!(h.shown(&[guard]), Vec::<u64>::new());
    h.set(BARK_SUBTITLES, SettingValue::Toggle(true));
    h.frame();
    assert_eq!(h.shown(&[guard]), [guard]);
}

#[test]
fn the_subtitle_settings_have_their_page_and_defaults() {
    let mut settings: Settings<()> = Settings::new();
    register_subtitle_settings(&mut settings).unwrap();
    let defs: Vec<_> = settings.defs().collect();
    assert_eq!(defs.len(), 5);
    assert!(defs.iter().all(|d| d.category == SUBTITLES_CATEGORY));
    let get = |name| settings.get(name).cloned();
    assert_eq!(
        get(CONVERSATION_SUBTITLES),
        Some(SettingValue::Toggle(true))
    );
    assert_eq!(get(BARK_SUBTITLES), Some(SettingValue::Toggle(true)));
    assert_eq!(get(SPEAKER_NAMES), Some(SettingValue::Toggle(true)));
    assert_eq!(
        get(SUBTITLE_SIZE),
        Some(SettingValue::Choice("medium".to_owned()))
    );
    assert_eq!(get(SUBTITLE_BACKGROUND), Some(SettingValue::Decimal(0.5)));
    assert_eq!(subtitle_size(get(SUBTITLE_SIZE).as_ref()), 36.0);
    assert_eq!(
        subtitle_size(Some(&SettingValue::Choice("small".into()))),
        28.0
    );
    assert_eq!(backing_opacity(get(SUBTITLE_BACKGROUND).as_ref()), 0.5);
}

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_subtitles_show_only_messages() {
    let mut h = Harness::new();
    h.texts = Some(TestTexts::prefixed(&[
        ("character.guard.name", "Guard"),
        ("hhhhh1", "Halt there."),
    ]));
    let guard = h.guard(Vec3::new(0.0, 0.0, -10.0));
    h.bark(guard);
    h.frame();
    assert_eq!(h.shown(&[guard]), [guard]);
    let name = h.ui.text(SUBTITLE_SCREEN, subtitle_name(guard));
    assert_eq!(name, Some("@Guard"));
    // The line shows by its tag, in the current language.
    let line = h.ui.text(SUBTITLE_SCREEN, subtitle_line(guard));
    assert_eq!(line, Some("@Halt there."));
    assert_eq!(unprefixed(&h.ui, SUBTITLE_SCREEN, &[]), [""; 0]);
}
