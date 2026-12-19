//! ENG-UI's budget scene (ENG-UI, Budget): the inventory's transfer view with 200 stacks on
//! each side, over a game HUD of 50 widgets, with 3 bark subtitles and 4 notifications
//! showing, navigated with a gamepad while the per-phase timers time the UI update and,
//! with a detail timer, the formatting of its messages through a localizer (ENG-LOC, Budget).
//! The performance overlay's cost is measured over it too (ENG-DIAG, Budget).

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_content::{
    Arg, DefaultMessages, ENGINE_ROOT, GAME_ROOT, KindRegistry, LanguageRules, Localizer,
    LogicRegistry, MessageFormatter, NoValues, Number, validate,
};
use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial::EntryRef;
use mudwright_core::{BudgetRow, DetailTimer, Timers};
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_platform::{
    ActionRegistry, Binding, Bindings, DeviceEvent, DeviceId, EnabledSets, GamepadAxis,
    GamepadButton, Input, InputMapper, Slot, Stick,
};
use mudwright_ui::{Decl, Key, Ui, Viewport, WidgetId};
use mudwright_world::dialogue::{
    DialogueSettings, DialogueTable, register_conversations, register_dialogue_logic, say,
    set_dialogues,
};
use mudwright_world::effects::SharedLogic;
use mudwright_world::entity_logic::with_streaming;
use mudwright_world::{
    AreaTable, Carrier, ComponentTypes, EffectQueue, EntityKinds, LogicFns, NoBounds, Notice,
    Streaming, apply_ui_commands, install_notifications, notify, queue_ui_commands,
    register_components, register_entity_logic, register_world_kinds,
};

use crate::menu::{MenuActions, NavRepeat};
use crate::settings::Settings;
use crate::stack::{ScreenDecl, Screens, StateClass, ViewCamera, Views};
use crate::texts::{LocalizerTexts, SCREEN_TEXTS, TEXT_FORMAT_COLUMN};
use crate::{
    FrameReadout, INVENTORY_SCREEN, InventorySetup, NOTIFICATION_SCREEN, PERFORMANCE_OVERLAY,
    PERFORMANCE_SCREEN, SUBTITLE_SCREEN, SettingValue, SubtitleSetup, follow_transfer,
    notification_widget, open_transfer, register_inventory_screen, register_notification_screen,
    register_performance_overlay, register_performance_setting, register_subtitle_screen,
    register_subtitle_settings, subtitle_widget, transfer_row,
};

/// A frame of 60 fps.
const FRAME: Duration = Duration::from_micros(16_667);
const PAD: DeviceId = DeviceId(1);
const PLAYER: u64 = 1;
const HUD: &str = "hud";
/// The kinds of item the stacks are of; each stack holds one item, so none merge.
const ITEMS: usize = 20;
const STACKS: usize = 200;

/// Characters that carry and bark, and 20 kinds of item.
fn content() -> String {
    let mut c = String::from(
        "[[region]]\nid = \"vale\"\n\n[[character]]\nid = \"guard\"\nname = \"Guard\"\n\
         body = \"bodies/guard\"\n",
    );
    for i in 0..ITEMS {
        c.push_str(&format!(
            "\n[[item]]\nid = \"item_{i}\"\nname = \"Item number {i}\"\nmesh = \"items/i{i}\"\n"
        ));
    }
    c
}

const BARKS: &str = "dialogue bk\nnode call\n  speaker: Halt there, who goes along the road?\n";

/// The HUD's clock and stat lines.
const HUD_CLOCK: &str = "text.hud_clock";
const HUD_STAT: &str = "text.hud_stat";

/// The notification messages the scene posts, more than 60 s of it shows.
const QUEST_UPDATES: usize = 64;

/// The scene's messages in English: the screens' and the content's texts.
fn localizer() -> Localizer {
    let mut defaults = DefaultMessages::new();
    for &(key, text) in SCREEN_TEXTS {
        defaults.insert(ENGINE_ROOT, key, text).unwrap();
    }
    let mut game = vec![
        ("character.guard.name".to_owned(), "Guard".to_owned()),
        (HUD_CLOCK.to_owned(), "Time {minutes}:{seconds}".to_owned()),
        (
            HUD_STAT.to_owned(),
            "Stat {panel}.{line}: {value}".to_owned(),
        ),
    ];
    for i in 0..ITEMS {
        game.push((format!("item.item_{i}.name"), format!("Item number {i}")));
    }
    for i in 0..QUEST_UPDATES {
        game.push((
            format!("text.quest_update_{i}"),
            format!("The journal has a new entry, number {i}"),
        ));
    }
    for (key, text) in &game {
        defaults.insert(GAME_ROOT, key, text).unwrap();
        defaults.show_from(key, vec![GAME_ROOT.to_owned()]);
    }
    let formatter = MessageFormatter::new(LanguageRules::new("en"));
    Localizer::new(defaults, formatter, false)
}

/// The scene's world, screens, and input, each frame run as the facade's steps 1 and 4 are.
struct Scene {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    world: World,
    schedule: Schedule,
    mapper: InputMapper,
    menu: MenuActions,
    nav: NavRepeat,
    timers: Timers,
    localizer: Localizer,
    /// The detail timer of formatting (ENG-LOC, Budget).
    format_timer: DetailTimer,
    /// The messages formatted in the last frame.
    formatted: u32,
    guards: Vec<u64>,
    frames: u32,
}

impl Scene {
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
            ("world.toml".to_owned(), content()),
            ("barks.dlg".to_owned(), BARKS.to_owned()),
        ];
        let v = validate(&files, &kinds, &logic);
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let mut s = Streaming::new(AreaTable::default(), BTreeSet::new());
        s.set_definitions(Arc::new(entity_kinds.definitions(v.entries.values())));
        s.set_counter(100);
        let p = s.spawn_player(&mut world, PLAYER, Transform::default());
        world.insert(p, Carrier {});
        world.insert_resource(s);
        world.insert_resource(EffectQueue::default());
        world.insert_resource(SharedLogic(Rc::new(fns)));
        install_notifications(&mut world);
        set_dialogues(&world, Arc::new(DialogueTable::of(v.entries.values())));

        let mut registry = ActionRegistry::new();
        let menu = MenuActions::register(&mut registry);
        let mut b = Bindings::new(&registry);
        let pad = |input| Some(Binding::input(input));
        b.set(
            menu.navigate,
            Slot::Primary,
            pad(Input::GamepadStick(Stick::Left)),
        );
        let south = Input::GamepadButton(GamepadButton::South);
        let east = Input::GamepadButton(GamepadButton::East);
        b.set(menu.confirm, Slot::Primary, pad(south));
        b.set(menu.back, Slot::Primary, pad(east));
        let mut mapper = InputMapper::new(registry);
        mapper.set_bindings(b).unwrap();

        let mut settings = Settings::new();
        register_subtitle_settings(&mut settings).unwrap();
        register_performance_setting(&mut settings).unwrap();
        let mut screens = Screens::new();
        let decl = ScreenDecl::modal().pausing().sets(vec![menu.set]);
        register_inventory_screen(&mut screens, decl, InventorySetup::default());
        register_subtitle_screen(
            &mut screens,
            SubtitleSetup {
                bark_distance: 15.0,
            },
        );
        register_notification_screen(&mut screens);
        register_performance_overlay(&mut screens);
        screens.register(HUD, ScreenDecl::overlay(), hud());
        screens.set_state(&[HUD.to_owned()], false, false);
        let mut timers = Timers::new(std::env::temp_dir().join("mudwright-ui-budget"));
        let format_timer = timers.register_detail(TEXT_FORMAT_COLUMN).unwrap();
        let mut scene = Self {
            screens,
            ui: Ui::new(),
            settings,
            world,
            schedule,
            mapper,
            menu,
            nav: NavRepeat::default(),
            timers,
            localizer: localizer(),
            format_timer,
            formatted: 0,
            guards: Vec::new(),
            frames: 0,
        };
        scene.ui.set_frame_time(FRAME.as_secs_f32());
        scene.frame(&[DeviceEvent::GamepadConnected { pad: PAD }]);
        scene
    }

    /// Spawns a carrying guard at `at` and returns its persistent ID.
    fn guard(&mut self, at: Vec3) -> u64 {
        let entry = EntryRef {
            kind: "character".to_owned(),
            id: "guard".to_owned(),
        };
        let (id, e) = with_streaming(&mut self.world, |world, s| {
            let mut next = s.counter();
            let mut ids = || {
                next += 1;
                next - 1
            };
            let at = Transform::from_translation(at);
            let spawned = s.spawn_defined(world, &mut ids, &entry, at);
            s.set_counter(next);
            spawned
        })
        .flatten()
        .unwrap();
        self.world.insert(e, Carrier {});
        id
    }

    /// Gives one of `item` to `carrier` as its own stack.
    fn give(&mut self, carrier: u64, item: usize) -> u64 {
        let given = with_streaming(&mut self.world, |world, s| {
            let mut next = s.counter();
            let mut ids = || {
                next += 1;
                next - 1
            };
            let given = s.give(world, &mut ids, carrier, &format!("item_{item}"), 1);
            s.set_counter(next);
            given
        });
        given.unwrap().unwrap()[0]
    }

    /// One frame: step 1's device events and screen input, then step 4, the barks' pre-tick
    /// step, and the UI commands applied, as in a state that runs no ticks. The UI update's
    /// parts in steps 1 and 4 count toward its budget row (ENG-UI, Budget).
    fn frame(&mut self, events: &[DeviceEvent]) {
        self.timers.begin_frame();
        self.timers.begin_step(1);
        for e in events {
            self.mapper.handle(e);
        }
        let start = Instant::now();
        let mut input = self.screens.input(&mut self.ui);
        self.menu
            .route(&mut self.nav, FRAME, &mut self.mapper, &mut input);
        self.timers.add_row(BudgetRow::UiUpdate, start.elapsed());
        self.mapper.route();
        self.timers.end_step();

        self.schedule.run_phase(&mut self.world, Phase::PreTick);
        self.timers.begin_step(4);
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let camera = ViewCamera {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        };
        let texts = LocalizerTexts::new(&mut self.localizer, &NoValues);
        // The last frame's times, at the frame rate the scene runs at, as the facade hands
        // them to the performance overlay.
        let readout = FrameReadout {
            frame_time: FRAME,
            cpu: self.timers.last().main_thread,
            gpu: Some(Duration::from_millis(9)),
        };
        let views = Views::new(&self.settings)
            .with_world(&self.world)
            .with_camera(camera)
            .with_texts(&texts)
            .with_frame(readout);
        self.screens.declare(&mut self.ui, views);
        self.timers.add_detail(self.format_timer, texts.spent());
        self.formatted = texts.formatted();
        self.ui.end_frame();
        follow_transfer(&mut self.screens, Some(&self.world));
        self.screens.end_update(StateClass::Paused, false);
        self.timers.end_step();
        self.timers.end_frame();

        let commands = self.screens.take_commands();
        queue_ui_commands(&mut self.world, commands);
        apply_ui_commands(&mut self.world);
        let sets = self.screens.sets();
        self.mapper.enable(&EnabledSets {
            screens: sets.screens,
            state: Vec::new(),
        });
        self.frames += 1;
    }

    fn shown(&self, screen: &str, id: WidgetId) -> bool {
        self.ui.rect(screen, id).is_some()
    }

    /// The bark subtitles showing.
    fn subtitles(&self) -> usize {
        let shown = |&&g: &&u64| self.shown(SUBTITLE_SCREEN, subtitle_widget(g));
        self.guards.iter().filter(shown).count()
    }

    /// The notifications showing.
    fn notifications(&self) -> usize {
        (0..1_000)
            .filter(|&n| self.shown(NOTIFICATION_SCREEN, notification_widget(n)))
            .count()
    }

    /// Keeps the 3 barks and 4 notifications showing: a guard whose line ended barks again,
    /// and 4 messages are posted every 4.5 s, the time one shows and fades.
    fn keep_overlays(&mut self) {
        for i in 0..self.guards.len() {
            let g = self.guards[i];
            if !self.shown(SUBTITLE_SCREEN, subtitle_widget(g)) {
                let mut changes = Vec::new();
                say(&self.world, g, "bk", "call", &mut |f| changes.push(f));
                for f in changes {
                    f(&mut self.world);
                }
            }
        }
        if self.frames % 270 == 1 {
            for i in 0..4 {
                let text = format!("text.quest_update_{}", self.frames / 270 * 4 + i);
                notify(&self.world, Notice::new(&text));
            }
        }
    }
}

/// A game HUD of 50 widgets: 5 panels of 9 labels each, whose first label changes every
/// frame, as a clock or a compass does. Each label is a message of the game's.
fn hud() -> impl FnMut(&mut crate::stack::ScreenCx<'_>, &mut mudwright_ui::Screen<'_>) {
    let mut frame = 0u64;
    move |cx, screen| {
        frame += 1;
        let t = cx.texts();
        let minutes = Number::Int(i64::try_from(frame / 3600).unwrap_or_default());
        let seconds = format!("{:02}", frame / 60 % 60);
        let clock = [
            ("minutes", Arg::Number(minutes)),
            ("seconds", Arg::Text(&seconds)),
        ];
        for p in 0..5u32 {
            let decl = Decl::new()
                .key(Key::Index(p))
                .column()
                .at(20.0 + 300.0 * p as f32, 20.0);
            screen.panel(decl, |screen| {
                screen.label(Decl::new(), &t.content_with(HUD_CLOCK, &clock));
                for l in 1..9 {
                    let stat = [
                        ("panel", Arg::Number(Number::Int(p.into()))),
                        ("line", Arg::Number(Number::Int(l.into()))),
                        ("value", Arg::Number(Number::Int((10 * l + p).into()))),
                    ];
                    screen.label(Decl::new(), &t.content_with(HUD_STAT, &stat));
                }
            });
        }
    }
}

/// The 99th percentile of `times`.
fn p99(mut times: Vec<Duration>) -> Duration {
    times.sort();
    let at = (times.len() * 99).div_ceil(100).max(1) - 1;
    times.get(at).copied().unwrap_or_default()
}

// req: ENG-UI-043, ENG-LOC-023
#[test]
fn navigating_the_budget_scene_with_a_gamepad_keeps_the_ui_update_within_1_ms_and_formatting_within_0_1_ms()
 {
    let mut s = Scene::new();
    let mut player = Vec::new();
    for i in 0..STACKS {
        player.push(s.give(PLAYER, i % ITEMS));
    }
    // 3 guards in front of the camera, within the bark subtitle distance; the first one's
    // body is the transfer's other side.
    for x in [-2.0, 0.0, 2.0] {
        let g = s.guard(Vec3::new(x, 0.0, -5.0));
        s.guards.push(g);
    }
    let body = s.guards[0];
    let theirs: Vec<u64> = (0..STACKS).map(|i| s.give(body, (i + 7) % ITEMS)).collect();
    open_transfer(&mut s.world, body);
    for _ in 0..3 {
        s.keep_overlays();
        s.frame(&[]);
    }
    assert!(s.screens.is_open(INVENTORY_SCREEN));
    assert_eq!(s.subtitles(), 3);
    assert_eq!(s.notifications(), 4);
    // Each list declares the 12 rows in view and the one below.
    let declared = |s: &Scene, ids: &[u64], row: fn(u64) -> WidgetId| {
        ids.iter()
            .filter(|&&id| s.shown(INVENTORY_SCREEN, row(id)))
            .count()
    };
    assert_eq!(declared(&s, &player, crate::inventory_row), 13);
    assert_eq!(declared(&s, &theirs, transfer_row), 13);
    // Every text shows its message: none shows a key, as a message missing would.
    for screen in [INVENTORY_SCREEN, SUBTITLE_SCREEN, NOTIFICATION_SCREEN, HUD] {
        let texts = s.ui.texts(screen);
        assert!(!texts.is_empty(), "{screen}");
        let keys: Vec<&str> = texts
            .into_iter()
            .filter(|t| t.starts_with("text.") || t.starts_with("item."))
            .collect();
        assert_eq!(keys, [""; 0], "{screen}");
    }

    // 60 s of navigating: in each 10 s, the stick taps sideways to the other list, then
    // holds down or up, the toolkit repeating its steps through the rows.
    let axis = |axis, value| DeviceEvent::GamepadAxis {
        pad: PAD,
        axis,
        value,
    };
    let mut times = Vec::new();
    let mut formatting = Vec::new();
    let mut formatted = 0u32;
    let mut moved = BTreeSet::new();
    for f in 0..3_600u32 {
        let phase = f / 600;
        let at = f % 600;
        let side = if phase % 2 == 0 { 1.0 } else { -1.0 };
        let vertical = if phase % 4 < 2 { -1.0 } else { 1.0 };
        let events = match at {
            0 => vec![axis(GamepadAxis::LeftX, side)],
            6 => vec![axis(GamepadAxis::LeftX, 0.0)],
            12 => vec![axis(GamepadAxis::LeftY, vertical)],
            599 => vec![axis(GamepadAxis::LeftY, 0.0)],
            _ => Vec::new(),
        };
        s.keep_overlays();
        s.frame(&events);
        times.push(s.timers.last().row(BudgetRow::UiUpdate));
        formatting.push(s.timers.last().detail(s.format_timer));
        formatted = formatted.max(s.formatted);
        moved.insert(s.ui.focused(INVENTORY_SCREEN));
        if f % 600 == 300 {
            assert_eq!(s.subtitles(), 3, "frame {f}");
            assert!(s.notifications() >= 4, "frame {f}");
        }
    }
    // The navigation went through both lists.
    let rows = |ids: &[u64], row: fn(u64) -> WidgetId| {
        ids.iter()
            .filter(|&&id| moved.contains(&Some(row(id))))
            .count()
    };
    let (ours, other) = (
        rows(&player, crate::inventory_row),
        rows(&theirs, transfer_row),
    );
    assert!(ours >= 90 && other >= 90, "{ours} and {other} rows focused");

    // CI runners and parallel slots share their CPU, so they allow 3 times the bounds.
    let shared = std::env::var_os("CI").is_some() || std::env::var_os("MUDWRIGHT_SLOT").is_some();
    let factor = if shared { 3 } else { 1 };
    let measured = p99(times);
    let bound = Duration::from_millis(1);
    eprintln!("the budget scene's UI update: 99th percentile {measured:?} (bound {bound:?})");
    assert!(measured <= bound * factor, "{measured:?} over {bound:?}");
    // ENG-LOC-023: the formatting detail timer, a part of the UI update.
    let measured = p99(formatting);
    let bound = Duration::from_micros(100);
    eprintln!(
        "the budget scene's formatting of up to {formatted} messages a frame: 99th percentile \
         {measured:?} (bound {bound:?})"
    );
    assert!(formatted >= 80, "{formatted} messages formatted");
    assert!(measured <= bound * factor, "{measured:?} over {bound:?}");
}

// The 0.1 ms bound holds on the dev server; CI runners and parallel slots share their CPU and
// allow 3 times it, and the reference machine's check is deferred (ENG-DIAG-012 in
// impl/deferred.toml).
// req: ENG-DIAG-012
#[test]
fn the_performance_overlay_adds_at_most_0_1_ms_to_the_mean_ui_update() {
    let mut s = Scene::new();
    for i in 0..STACKS {
        s.give(PLAYER, i % ITEMS);
    }
    let g = s.guard(Vec3::new(0.0, 0.0, -5.0));
    s.guards.push(g);
    let body = s.guards[0];
    for i in 0..STACKS {
        s.give(body, (i + 7) % ITEMS);
    }
    open_transfer(&mut s.world, body);
    let overlay = |s: &mut Scene, on: bool| {
        s.settings
            .set(&mut (), PERFORMANCE_OVERLAY, SettingValue::Toggle(on))
            .unwrap();
    };
    // Warm up both ways, and check the overlay shows its lines while on.
    for on in [true, false] {
        overlay(&mut s, on);
        for _ in 0..60 {
            s.keep_overlays();
            s.frame(&[]);
        }
        assert_eq!(s.ui.texts(PERFORMANCE_SCREEN).len(), if on { 4 } else { 0 });
    }
    // Two runs of 600 frames each, with the overlay on and off, taken in alternating blocks
    // of 60 frames so a change in the machine's load weighs on both alike.
    let (mut with, mut without) = (Vec::new(), Vec::new());
    for block in 0..20 {
        let on = block % 2 == 0;
        overlay(&mut s, on);
        for _ in 0..60 {
            s.keep_overlays();
            s.frame(&[]);
            let time = s.timers.last().row(BudgetRow::UiUpdate);
            if on { &mut with } else { &mut without }.push(time);
        }
    }
    assert!(s.ui.texts(PERFORMANCE_SCREEN).is_empty());
    let mean = |times: &[Duration]| times.iter().sum::<Duration>() / times.len() as u32;
    let (on, off) = (mean(&with), mean(&without));
    let shared = std::env::var_os("CI").is_some() || std::env::var_os("MUDWRIGHT_SLOT").is_some();
    let bound = Duration::from_micros(100) * if shared { 3 } else { 1 };
    eprintln!(
        "the budget scene's mean UI update: {on:?} with the performance overlay, {off:?} without"
    );
    assert!(on.saturating_sub(off) <= bound, "{on:?} against {off:?}");
}
