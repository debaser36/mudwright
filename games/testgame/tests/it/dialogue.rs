//! A conversation in the test game with its dialogue screen pausing ticks and not pausing them,
//! and a voiced line under the advance setting, with a pause menu opened over it. The frames
//! run as the main loop runs them, with a world holding a conversation and voice-over as a
//! world session would, and the clip cooked from a source file and mixed without a device.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use mudwright::{AudioStateSettings, FrameSteps, Runner, StateId, TickCx, audio_mode};
use mudwright_assets::{Assets, PackageStack, step2};
use mudwright_audio::{Audio, Listener, MixConfig, Mixer, sound_kind};
use mudwright_content::{
    DefaultMessages, GAME_ROOT, KindRegistry, LanguageRules, Localizer, LogicRegistry,
    MessageFormatter, RunValue, entry_texts, validate,
};
use mudwright_core::WorkerPool;
use mudwright_core::math::Vec3;
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_platform::InputMapper;
use mudwright_screens::{
    DIALOGUE_SCREEN, LocalizerTexts, PAUSE_MENU_SCREEN, ScreenInput, Settings, Views,
    conversation_frame, dialogue_option, follow_conversation,
};
use mudwright_ui::Viewport;
use mudwright_world::dialogue::{
    DialogueTable, LineAdvance, Shown, VoiceClips, register_conversations, register_dialogue_logic,
    set_dialogues, shown, start_conversation,
};
use mudwright_world::effects::SharedLogic;
use mudwright_world::{
    AreaTable, ComponentTypes, EntityKinds, LogicFns, NoBounds, Streaming, VoiceOver,
    VoiceSettings, WorldVars, install_effects, message_globals, queue_ui_commands,
    register_components, register_entity_logic, register_world_kinds,
};

const FRAME: Duration = Duration::from_micros(16_667);
const RATE: u32 = 48_000;
const PLAYER: u64 = 1;
const ASKED: &str = "vars.world.asked";

const PEOPLE: &str = r#"
[[region]]
id = "camp"

[[character]]
id = "keeper"
name = "Keeper"
body = "bodies/keeper"

[[vars]]
id = "world"
vars = { asked = false }
"#;

/// A topic with one effect, and a topic with a voiced line.
const TALK: &str = r#"dialogue camp
topic ask for keeper
  menu "Ask" #line:ask001
  do vars.world.asked = true
  speaker: Asked. #line:ask002
topic listen for keeper
  menu "Listen" #line:lis001
  speaker: A voiced line. #line:voice1
  speaker: After it. #line:voice2
"#;

/// The level of the clip's constant samples.
const LEVEL: i16 = 8_000;

/// A mono 48 kHz WAV file of `seconds` of the constant sample [`LEVEL`].
fn wav(seconds: f64) -> Vec<u8> {
    let frames = (seconds * f64::from(RATE)).round() as u32;
    let data = frames * 2;
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for _ in 0..frames {
        out.extend_from_slice(&LEVEL.to_le_bytes());
    }
    out
}

/// Whether an output sample is the clip's.
fn audible(s: f32) -> bool {
    s.abs() > 0.01 * f32::from(LEVEL) / 32_768.0
}

struct Dir(std::path::PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-dialogue-{}-{}",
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

/// A world with the player and the keeper 1 m from them, who owns [`TALK`], under the test
/// game's dialogue settings with `advance`; its schedule and the keeper's ID.
/// The world, its schedule, the keeper's ID, and a localizer showing the `engine` root's
/// messages and the content's in English, as the main loop's localization does.
fn world(game: &mudwright::Game, advance: LineAdvance) -> (World, Schedule, u64, Localizer) {
    let mut world = World::new();
    register_components(&mut world);
    let mut schedule = ScheduleBuilder::new();
    install_effects(&mut world, &mut schedule);
    let mut settings = game.dialogue.clone();
    settings.advance = advance;
    register_conversations(&mut world, &mut schedule, settings);
    world.end_startup();
    let schedule = schedule.build(&mut world);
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
        ("talk.dlg".to_owned(), TALK.to_owned()),
    ];
    let v = validate(&files, &kinds, &logic);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let mut defaults = DefaultMessages::new();
    mudwright::add_engine_messages(&mut defaults);
    for c in v.entries.values() {
        for t in entry_texts(&c.entry, &kinds) {
            defaults.insert(GAME_ROOT, &t.key, &t.text).unwrap();
            defaults.show_from(&t.key, vec![GAME_ROOT.to_owned()]);
        }
    }
    let formatter = MessageFormatter::new(LanguageRules::new("en"));
    let localizer = Localizer::new(defaults, formatter, false);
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
        id: "keeper".to_owned(),
    };
    let at = Transform::from_translation(Vec3::new(1.0, 0.0, 0.0));
    let (keeper, _) = s.spawn_defined(&mut world, &mut ids, &entry, at).unwrap();
    world.insert_resource(s);
    world.insert_resource(SharedLogic(std::rc::Rc::new(fns)));
    world.insert_resource(WorldVars(
        [(ASKED.to_owned(), RunValue::Bool(false))].into(),
    ));
    world.insert_resource(VoiceClips::new());
    set_dialogues(&world, Arc::new(DialogueTable::of(v.entries.values())));
    (world, schedule, keeper, localizer)
}

/// The world's tick phases, and game code that starts a conversation with the keeper when
/// asked to.
struct Steps<'a> {
    world: &'a mut World,
    schedule: &'a mut Schedule,
    keeper: u64,
    talk: &'a mut bool,
    ticks: &'a mut usize,
    confirm: bool,
}

impl FrameSteps for Steps<'_> {
    fn input(&mut self, _: &mut InputMapper) {}

    fn screens(&mut self, _: &mut InputMapper, input: &mut ScreenInput<'_>) {
        if self.confirm {
            input.confirm();
        }
    }

    fn tick(&mut self, _: &mut TickCx<'_>) {
        *self.ticks += 1;
        if std::mem::take(self.talk) {
            let mut changes = Vec::new();
            assert!(start_conversation(self.world, self.keeper, &mut |f| {
                changes.push(f);
            }));
            for f in changes {
                f(self.world);
            }
        }
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            self.schedule.run_phase(self.world, phase);
        }
    }
}

/// The test game in Play over a world with the keeper, with voice-over in English from a
/// source folder holding a 4 s clip for the voiced line, run frame by frame.
struct Game {
    runner: Runner,
    settings: Settings<mudwright::SettingTargets>,
    world: World,
    schedule: Schedule,
    keeper: u64,
    localizer: Localizer,
    talk: bool,
    ticks: usize,
    _src: Dir,
    _cache: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
    audio: Audio,
    mixer: Mixer,
    vo: VoiceOver,
    /// Every frame's output, left and right summed.
    out: Vec<f32>,
}

impl Game {
    fn new(pausing: bool, advance: LineAdvance) -> Self {
        let mut game = testgame::game();
        testgame::set_dialogue_pausing(&mut game, pausing);
        let mut runner = Runner::new(
            std::mem::take(&mut game.states),
            game.registry.clone(),
            game.tick,
        );
        runner.set_screens(std::mem::take(&mut game.screens));
        let (world, schedule, keeper, localizer) = world(&game, advance);
        let src = Dir::new();
        let clip = src.0.join("voice/en/game/voice1.wav");
        std::fs::create_dir_all(clip.parent().unwrap()).unwrap();
        std::fs::write(clip, wav(4.0)).unwrap();
        let cache = Dir::new();
        let mut kinds = mudwright_assets::KindRegistry::new();
        kinds.register(sound_kind());
        let assets = Assets::with_sources(
            Arc::new(kinds),
            Arc::new(PackageStack::new()),
            &src.0,
            &cache.0,
            4,
        );
        let (mut audio, mixer) = Audio::open(MixConfig::default());
        audio.set_listener(Listener::default());
        let mut vo = VoiceOver::new(VoiceSettings::default());
        vo.set_language(Some("en"));
        let mut g = Self {
            runner,
            settings: std::mem::take(&mut game.settings),
            world,
            schedule,
            keeper,
            localizer,
            talk: false,
            ticks: 0,
            _src: src,
            _cache: cache,
            pool: WorkerPool::with_logical_cores(4),
            assets,
            audio,
            mixer,
            vo,
            out: Vec::new(),
        };
        for to in [StateId::MAIN_MENU, StateId::LOADING, StateId::PLAY] {
            let (r, _) = mudwright::Request::to(to, "test");
            let r = if to == StateId::LOADING {
                r.with_payload(mudwright::LoadTarget::NewGame)
            } else {
                r
            };
            g.runner.request(r);
            g.frame();
        }
        g.frame();
        assert_eq!(g.runner.states.current(), StateId::PLAY);
        g
    }

    /// Runs the assets crate until every cook, read, and load has finished.
    fn settle(&mut self) {
        loop {
            step2(&mut self.pool, &mut self.assets);
            if self.pool.pending() == 0 {
                step2(&mut self.pool, &mut self.assets);
                if self.pool.pending() == 0 {
                    return;
                }
            }
            self.pool.wait_for_results(1);
        }
    }

    fn frame(&mut self) {
        self.frame_with(false);
    }

    /// One frame: step 2's loads, steps 0 to 3, step 4 with the conversation followed, the
    /// UI commands queued or applied, and the conversation's frame; then step 6 with
    /// voice-over, the audio mode of the state, the flush, and a frame of output mixed.
    fn frame_with(&mut self, confirm: bool) {
        self.settle();
        let mut steps = Steps {
            world: &mut self.world,
            schedule: &mut self.schedule,
            keeper: self.keeper,
            talk: &mut self.talk,
            ticks: &mut self.ticks,
            confirm,
        };
        self.runner.frame(FRAME, &mut steps);
        follow_conversation(&mut self.runner.screens, Some(&self.world));
        // The screens show text through the content's localizer, with the message globals'
        // values read from the world.
        let globals = message_globals(&self.world);
        let texts = LocalizerTexts::new(&mut self.localizer, &globals);
        let views = Views::new(&self.settings)
            .with_world(&self.world)
            .with_texts(&texts);
        self.runner.ui_update(Viewport::new(1920, 1080), views);
        let commands = self.runner.screens.take_commands();
        let states = &self.runner.states;
        let runs_ticks = states.runs_ticks();
        queue_ui_commands(&mut self.world, commands);
        if !runs_ticks {
            mudwright_world::apply_ui_commands(&mut self.world);
        }
        let hold = states.current() == StateId::HOLD;
        conversation_frame(
            &self.runner.screens,
            &mut self.world,
            runs_ticks,
            hold,
            FRAME,
        );
        {
            let streaming = self.world.resource::<Streaming>();
            self.vo.update(
                &self.world,
                &streaming,
                1.0,
                FRAME,
                &mut self.assets,
                &mut self.audio,
            );
        }
        self.audio.stream(&mut self.assets);
        let mode = audio_mode(states, true, &AudioStateSettings::default(), false);
        self.audio.set_mode(mode);
        self.audio.flush(FRAME.as_secs_f64());
        let frames = (FRAME.as_secs_f64() * f64::from(RATE)).round() as usize;
        let mut out = vec![0.0; frames * 2];
        for chunk in out.chunks_mut(960) {
            self.mixer.mix(chunk);
            self.audio.poll();
        }
        self.out.extend(out.chunks(2).map(|c| c[0] + c[1]));
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    fn shown(&self) -> Shown {
        shown(&self.world)
    }

    fn line(&self) -> Option<String> {
        match self.shown() {
            Shown::Line { text, .. } => Some(text),
            _ => None,
        }
    }

    /// The dialogue screen's options, as the player sees them.
    fn options(&self) -> Vec<&str> {
        (0..)
            .map_while(|i| self.runner.ui.text(DIALOGUE_SCREEN, dialogue_option(i)))
            .collect()
    }

    /// Starts a conversation as the test game's interaction does, and waits for the menu.
    fn talk(&mut self) {
        self.talk = true;
        for _ in 0..10 {
            self.frame();
            if !self.options().is_empty() {
                return;
            }
        }
        panic!("no topic menu: {:?}", self.shown());
    }

    /// Picks the dialogue screen's option with `text` by focus and confirm.
    fn pick(&mut self, text: &str) {
        let options = self.options();
        let i = options
            .iter()
            .position(|o| o.ends_with(text))
            .unwrap_or_else(|| panic!("no {text} in {options:?}"));
        assert!(
            self.runner
                .ui
                .set_focus(DIALOGUE_SCREEN, dialogue_option(i))
        );
        self.frame_with(true);
    }

    /// Frames until the shown element changes, at most `limit`; how many.
    fn until_next(&mut self, limit: usize) -> usize {
        let before = self.shown();
        for n in 1..=limit {
            self.frame();
            if self.shown() != before {
                return n;
            }
        }
        panic!("the shown element didn't change in {limit} frames: {before:?}");
    }

    fn asked(&self) -> RunValue {
        self.world.resource::<WorldVars>().0[ASKED].clone()
    }

    /// The voiced line's clip and where it plays, in seconds.
    fn clip_at(&self) -> f64 {
        let playing = self.vo.playing();
        assert_eq!(playing.len(), 1, "one clip plays");
        self.audio.position(playing[0]).unwrap()
    }
}

// req: ENG-DLG-017
#[test]
fn a_topic_with_one_effect_completes_with_a_pausing_and_with_a_non_pausing_dialogue_screen() {
    for pausing in [true, false] {
        let mut g = Game::new(pausing, LineAdvance::Wait);
        g.talk();
        assert!(g.runner.screens.is_open(DIALOGUE_SCREEN));
        g.frames(2);
        let state = if pausing {
            StateId::PAUSED
        } else {
            StateId::PLAY
        };
        assert_eq!(g.runner.states.current(), state, "pausing: {pausing}");
        let ticks = g.ticks;
        g.pick("Ask");
        g.frames(3);
        assert_eq!(g.line().as_deref(), Some("Asked."), "pausing: {pausing}");
        assert_eq!(g.asked(), RunValue::Bool(true), "pausing: {pausing}");
        assert_eq!(
            g.ticks > ticks,
            !pausing,
            "ticks run only without the pause"
        );
        // Advancing the line ends the topic; leave ends the conversation.
        g.frame_with(true);
        g.frames(2);
        g.pick("leave");
        g.frames(4);
        assert!(!g.runner.screens.is_open(DIALOGUE_SCREEN));
        assert_eq!(g.runner.states.current(), StateId::PLAY);
        assert_eq!(g.asked(), RunValue::Bool(true));
    }
}

/// Picks the voiced topic and waits for its line to show.
fn voiced(g: &mut Game) {
    g.talk();
    g.pick("Listen");
    for _ in 0..30 {
        if g.line().as_deref() == Some("A voiced line.") {
            return;
        }
        g.frame();
    }
    panic!("the voiced line didn't show: {:?}", g.shown());
}

// req: ENG-DLG-017
#[test]
fn with_a_pausing_dialogue_screen_and_the_advance_setting_a_4_s_voiced_line_advances_after_4_s() {
    let mut g = Game::new(true, LineAdvance::Auto);
    voiced(&mut g);
    assert_eq!(g.runner.states.current(), StateId::PAUSED);
    let heard = g.out.len();
    let frames = g.until_next(400);
    assert_eq!(g.line().as_deref(), Some("After it."));
    // 4 s ± one frame at 60 frames a second.
    assert!((239..=241).contains(&frames), "{frames} frames");
    // The clip played while the line showed.
    let played = g.out[heard..].iter().filter(|&&s| audible(s)).count();
    let played = played as f64 / f64::from(RATE);
    assert!((played - 4.0).abs() <= 0.02, "{played} s of the clip");
}

// req: ENG-DLG-017
#[test]
fn a_pause_menu_over_a_voiced_line_for_10_s_freezes_line_and_clip_together() {
    let mut g = Game::new(true, LineAdvance::Auto);
    voiced(&mut g);
    let heard = g.out.len();
    g.frames(120);
    let at = g.clip_at();
    assert!((at - 2.0).abs() <= 0.02, "the clip is {at} s in after 2 s");

    // A pause menu over the dialogue screen for 10 s.
    g.runner.screens.open(PAUSE_MENU_SCREEN);
    g.frame();
    assert_eq!(g.runner.screens.focus_holder(), Some(PAUSE_MENU_SCREEN));
    let paused_at = g.clip_at();
    let quiet = g.out.len();
    g.frames(600 - 1);
    assert_eq!(g.line().as_deref(), Some("A voiced line."));
    assert!((g.clip_at() - paused_at).abs() < 1e-9, "the clip holds");
    assert!(
        g.out[quiet..].iter().all(|&s| !audible(s)),
        "the clip is silent"
    );

    // Closing it: line and clip go on together, the line for the rest of its 4 s.
    g.runner.screens.close(PAUSE_MENU_SCREEN);
    let rest = g.until_next(400);
    assert_eq!(g.line().as_deref(), Some("After it."));
    // The frame the menu opened in froze the line already.
    let counted = 120 + rest;
    assert!(
        (239..=241).contains(&counted),
        "{counted} frames of line time"
    );
    let played = g.out[heard..].iter().filter(|&&s| audible(s)).count();
    let played = played as f64 / f64::from(RATE);
    assert!(
        (played - 4.0).abs() <= 0.03,
        "{played} s of the clip in all"
    );
}
