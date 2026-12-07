use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use mudwright_audio::{Audio, Bus, MixConfig, Mixer, Sound, SoundData};
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, RunValue, Type, Validated, validate, validate_stack,
};
use mudwright_ecs::World;

use super::*;
use crate::effects::{LogicFns, condition_holds};
use crate::place::{NoBounds, register_world_kinds};

/// Seconds per frame of the rig: 10 ms, one mix call each.
const STEP: f64 = 0.01;
/// Output frames per step at 48 kHz.
const FRAMES: usize = 480;
/// The level of a track's test sound at full gain.
const FULL: f32 = 0.5;

/// What the test queries read: whether the player is engaged in combat, and in the cellar.
#[derive(Default)]
struct Flags {
    engaged: bool,
    cellar: bool,
}

/// `engaged()` and `in_cellar()`, the test's stand-ins for combat engagement with the
/// player and being in the cellar's interior.
fn logic() -> (LogicRegistry, LogicFns) {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    logic.query("engaged", Vec::new(), Type::Bool);
    fns.queries.push(Rc::new(|world, _| {
        RunValue::Bool(world.try_resource::<Flags>().is_some_and(|f| f.engaged))
    }));
    logic.query("in_cellar", Vec::new(), Type::Bool);
    fns.queries.push(Rc::new(|world, _| {
        RunValue::Bool(world.try_resource::<Flags>().is_some_and(|f| f.cellar))
    }));
    (logic, fns)
}

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    kinds
}

fn content(text: &str) -> Validated {
    let (logic, _) = logic();
    let v = validate(&[("m.toml".to_owned(), text.to_owned())], &kinds(), &logic);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    v
}

/// A looping stereo sound of a constant level in the left channel, or the right.
fn constant(left: bool) -> Sound {
    let level = (FULL * 32_768.0) as i16;
    let frame = if left { [level, 0] } else { [0, level] };
    Arc::new(SoundData::new(48_000, 2, frame.repeat(4_800)).unwrap())
}

/// A selector, both halves of the audio crate, and a world with the test flags. Each step
/// updates the selector, flushes, and mixes 10 ms.
struct Rig {
    world: World,
    fns: LogicFns,
    audio: Audio,
    mixer: Mixer,
    sounds: BTreeMap<String, Sound>,
    selector: Selector,
    t: f64,
    out: Vec<f32>,
}

impl Rig {
    /// `left` plays in the left channel and `right` in the right, so the output tells
    /// which track is how loud.
    fn new(selector: Selector, tracks: Vec<Track>, left: &str, right: &str) -> Self {
        let (audio, mixer) = Audio::open(MixConfig::default());
        let mut world = World::new();
        world.insert_resource(Flags::default());
        let mut sounds = BTreeMap::new();
        sounds.insert(left.to_owned(), constant(true));
        sounds.insert(right.to_owned(), constant(false));
        let mut rig = Self {
            world,
            fns: logic().1,
            audio,
            mixer,
            sounds,
            selector,
            t: 0.0,
            out: vec![0.0; FRAMES * 2],
        };
        rig.selector.set_tracks(tracks);
        rig
    }

    fn flags(&mut self) -> std::cell::RefMut<'_, Flags> {
        self.world.resource_mut::<Flags>()
    }

    /// One step; the left and right levels at its end, as gains of the full level.
    fn step(&mut self) -> (f32, f32) {
        let (world, fns, sounds) = (&self.world, &self.fns, &self.sounds);
        self.selector.update(
            &|c| condition_holds(world, fns, c),
            &mut |path| sounds.get(path).cloned().map(Into::into),
            &mut self.audio,
            STEP,
        );
        self.audio.flush(STEP);
        self.mixer.mix(&mut self.out);
        self.t += STEP;
        self.levels()
    }

    /// The left and right levels at the end of the last step.
    fn levels(&self) -> (f32, f32) {
        let last = &self.out[self.out.len() - 2..];
        (last[0] / FULL, last[1] / FULL)
    }

    /// Steps until `t`; the levels at the end of the last step taken so far.
    fn run_to(&mut self, t: f64) -> (f32, f32) {
        let mut levels = self.levels();
        while self.t < t - 1e-9 {
            levels = self.step();
        }
        levels
    }
}

const TRACKS: &str = r#"
[[music_track]]
id = "exploration"
sound = "music/exploration.ogg"

[[music_track]]
id = "combat"
sound = "music/combat.ogg"
priority = 10
condition = "engaged()"
"#;

/// The exploration track in the left channel, combat in the right.
fn music() -> Rig {
    let v = content(TRACKS);
    let tracks = tracks(v.entries.values(), MUSIC_TRACK_KIND);
    Rig::new(
        Selector::music(),
        tracks,
        "music/exploration.ogg",
        "music/combat.ogg",
    )
}

fn full(level: f32) -> bool {
    level > 0.999
}

fn silent(level: f32) -> bool {
    level.abs() < 1e-3
}

// req: ENG-AUD-018, ENG-AUD-044
#[test]
fn a_track_entry_has_a_sound_a_condition_a_priority_and_default_fade_and_linger() {
    let v = content(TRACKS);
    let t = tracks(v.entries.values(), MUSIC_TRACK_KIND);
    let combat = t.iter().find(|t| &*t.id == "combat").unwrap();
    assert_eq!(&*combat.sound, "music/combat.ogg");
    assert_eq!(combat.priority, 10);
    assert!(combat.condition.is_some());
    assert_eq!((combat.fade, combat.linger), (DEFAULT_FADE, DEFAULT_LINGER));
    assert_eq!((DEFAULT_FADE, DEFAULT_LINGER), (2.0, 5.0));
    let exploration = t.iter().find(|t| &*t.id == "exploration").unwrap();
    assert_eq!((exploration.priority, &exploration.condition), (0, &None));

    let (logic, _) = logic();
    let bad = "[[ambience_bed]]\nid = \"wind\"\nsound = \"a/wind.ogg\"\nfade = -1.0\n";
    let v = validate(&[("b.toml".to_owned(), bad.to_owned())], &kinds(), &logic);
    assert_eq!(v.errors.len(), 1, "{:?}", v.errors);
    assert!(
        v.errors[0]
            .to_string()
            .contains("`fade` must be at least 0")
    );
}

// req: ENG-AUD-018
#[test]
fn engaging_in_combat_crossfades_to_the_combat_track_and_ending_it_crossfades_back() {
    let mut rig = music();
    let (l, r) = rig.run_to(3.0);
    assert!(full(l) && silent(r), "exploration plays alone: {l} {r}");
    assert_eq!(rig.selector.current(), Some("exploration"));

    let engaged = 3.07;
    rig.run_to(engaged);
    rig.flags().engaged = true;
    // Halfway through, both are audible: a crossfade, not a cut.
    let (l, r) = rig.run_to(engaged + 1.25);
    assert!(l > 0.05 && l < 0.95 && r > 0.05 && r < 0.95, "{l} {r}");
    // Within the fade time plus 0.5 s, combat plays alone.
    let (l, r) = rig.run_to(engaged + 2.0 + 0.5);
    assert!(silent(l) && full(r), "combat plays alone: {l} {r}");

    let ended = rig.t + 0.03;
    rig.run_to(ended);
    rig.flags().engaged = false;
    let (l, r) = rig.run_to(ended + 5.0 + 2.0 + 0.5);
    assert!(
        full(l) && silent(r),
        "exploration plays alone again: {l} {r}"
    );
    assert_eq!(rig.selector.current(), Some("exploration"));
}

// req: ENG-AUD-044
#[test]
fn combat_music_lingers_through_a_short_break_and_gives_way_5_s_after_combat_ends() {
    let mut rig = music();
    rig.run_to(3.07);
    rig.flags().engaged = true;
    let (l, r) = rig.run_to(6.07);
    assert!(silent(l) && full(r), "{l} {r}");

    // Combat ends and starts again 3 s later: the combat track plays throughout.
    rig.flags().engaged = false;
    while rig.t < 9.07 - 1e-9 {
        let (l, r) = rig.step();
        assert!(silent(l) && full(r), "at {:.2} s: {l} {r}", rig.t);
    }
    rig.flags().engaged = true;
    while rig.t < 16.03 - 1e-9 {
        let (l, r) = rig.step();
        assert!(silent(l) && full(r), "at {:.2} s: {l} {r}", rig.t);
    }

    // Combat ends for good: the crossfade starts 5 s ± 0.25 s later, whether it ends just
    // after a 4 Hz evaluation or just before one.
    for end in [16.03, 30.24] {
        rig.flags().engaged = true;
        let (l, r) = rig.run_to(end);
        assert!(silent(l) && full(r), "{l} {r}");
        let ended = rig.t;
        rig.flags().engaged = false;
        let started = loop {
            let (l, r) = rig.step();
            if !silent(l) || !full(r) {
                break rig.t;
            }
            assert!(rig.t < ended + 6.0, "no crossfade");
        };
        let after = started - ended;
        assert!(
            (after - 5.0).abs() <= 0.25,
            "the crossfade started {after:.3} s after"
        );
        let (l, r) = rig.run_to(started + 2.0 + 0.5);
        assert!(full(l) && silent(r), "{l} {r}");
    }
}

// req: ENG-AUD-019
#[test]
fn equal_priorities_from_two_mods_play_the_same_track_in_either_load_order() {
    let (logic, _) = logic();
    let mod_layer = |id: &str, track: &str| Layer {
        mod_id: Some(id.to_owned()),
        files: vec![(
            format!("{id}.toml"),
            format!(
                "[[music_track]]\nid = \"{track}\"\nsound = \"music/{track}.ogg\"\npriority = 5\n"
            ),
        )],
    };
    let game = Layer {
        mod_id: None,
        files: vec![("game.toml".to_owned(), TRACKS.to_owned())],
    };
    let mut winners = Vec::new();
    for order in [["zeta", "alpha"], ["alpha", "zeta"]] {
        let layers = [
            game.clone(),
            mod_layer(&format!("mod_{}", order[0]), &format!("{}_theme", order[0])),
            mod_layer(&format!("mod_{}", order[1]), &format!("{}_theme", order[1])),
        ];
        let report = validate_stack(&layers, &kinds(), &logic);
        assert!(
            report.content.errors.is_empty(),
            "{:?}",
            report.content.errors
        );
        let mut tracks = tracks(report.content.entries.values(), MUSIC_TRACK_KIND);
        // The selector ranks them itself, whatever order it gets them in.
        for reversed in [false, true] {
            if reversed {
                tracks.reverse();
            }
            let mut rig = Rig::new(Selector::music(), tracks.clone(), "-", "-");
            rig.run_to(1.0);
            winners.push(rig.selector.current().map(str::to_owned));
        }
    }
    assert_eq!(winners, vec![Some("alpha_theme".to_owned()); 4]);
}

// req: ENG-AUD-025
#[test]
fn walking_into_the_cellar_crossfades_to_its_bed_on_the_ambience_bus() {
    let beds = r#"
[[ambience_bed]]
id = "outdoor"
sound = "ambience/wind.ogg"

[[ambience_bed]]
id = "cellar"
sound = "ambience/cellar.ogg"
priority = 10
condition = "in_cellar()"
"#;
    let v = content(beds);
    let beds = tracks(v.entries.values(), AMBIENCE_BED_KIND);
    let mut rig = Rig::new(
        Selector::beds(),
        beds,
        "ambience/wind.ogg",
        "ambience/cellar.ogg",
    );
    // The music bus is silent: what plays is on the ambience bus.
    rig.audio.set_bus_volume(Bus::Music, 0.0);
    let (l, r) = rig.run_to(3.0);
    assert!(full(l) && silent(r), "outdoor bed: {l} {r}");

    let entered = 3.07;
    rig.run_to(entered);
    rig.flags().cellar = true;
    let (l, r) = rig.run_to(entered + 2.0 + 0.5);
    assert!(silent(l) && full(r), "cellar bed: {l} {r}");
    assert_eq!(rig.selector.current(), Some("cellar"));

    rig.audio.set_bus_volume(Bus::Ambience, 0.0);
    let (l, r) = rig.run_to(rig.t + 0.1);
    assert!(silent(l) && silent(r), "ambience bus muted: {l} {r}");
}

/// Three tracks without linger, switched faster than they fade, never ask for more than
/// the two reserved voices: the last winner always ends up audible.
#[test]
fn fast_switches_reuse_the_fading_track_and_never_lose_the_winner() {
    let text = r#"
[[music_track]]
id = "calm"
sound = "music/calm.ogg"
linger = 0.0

[[music_track]]
id = "tense"
sound = "music/tense.ogg"
priority = 5
linger = 0.0
condition = "in_cellar()"

[[music_track]]
id = "fight"
sound = "music/fight.ogg"
priority = 10
linger = 0.0
condition = "engaged()"
"#;
    let v = content(text);
    let t = tracks(v.entries.values(), MUSIC_TRACK_KIND);
    let mut rig = Rig::new(Selector::music(), t, "music/calm.ogg", "music/fight.ogg");
    rig.sounds
        .insert("music/tense.ogg".to_owned(), constant(true));
    rig.run_to(3.0);
    for (at, engaged, cellar) in [
        (3.0, true, false),
        (3.5, false, true),
        (4.0, true, true),
        (4.3, false, false),
        (4.6, true, false),
    ] {
        rig.run_to(at);
        let mut f = rig.flags();
        f.engaged = engaged;
        f.cellar = cellar;
    }
    let (l, r) = rig.run_to(4.6 + 2.0 + 0.5);
    assert_eq!(rig.selector.current(), Some("fight"));
    assert!(silent(l) && full(r), "{l} {r}");
    assert!(rig.audio.live_voices() <= 2);
}

/// A track whose sound isn't there plays silence, and still counts as playing.
#[test]
fn a_track_without_its_sound_plays_silence() {
    let v = content(TRACKS);
    let t = tracks(v.entries.values(), MUSIC_TRACK_KIND);
    let mut rig = Rig::new(Selector::music(), t, "-", "music/combat.ogg");
    let (l, r) = rig.run_to(3.0);
    assert!(silent(l) && silent(r));
    assert_eq!(rig.selector.current(), Some("exploration"));
    rig.flags().engaged = true;
    let (_, r) = rig.run_to(6.0);
    assert!(full(r));
}

// req: ENG-AUD-036
#[test]
fn loading_a_save_stops_every_voice_and_selects_the_music_again_fading_it_in() {
    let mut rig = music();
    rig.flags().engaged = true;
    let (_, r) = rig.run_to(3.0);
    assert!(full(r) && rig.selector.current() == Some("combat"));
    let combat = rig.selector.current.as_ref().and_then(|p| p.voice).unwrap();
    // A looping emitter's stand-in, at half the level in the left channel.
    let emitter = rig.audio.play(
        constant(true),
        Play {
            volume: 0.5,
            looping: true,
            ..Play::default()
        },
    );
    let (l, r) = rig.run_to(3.5);
    assert!((l - 0.5).abs() < 1e-3 && full(r), "{l} {r}");

    // The load, into a scene without combat: every voice stops, and the music starts over.
    rig.flags().engaged = false;
    rig.audio.stop_all();
    rig.selector.restart(&mut rig.audio);
    let (l, r) = rig.step();
    assert!(
        l < 0.05 && silent(r),
        "after the load's first frame, only the new track fading in: {l} {r}"
    );
    rig.step();
    assert!(!rig.audio.is_live(combat) && !rig.audio.is_live(emitter));
    assert_eq!(rig.selector.current(), Some("exploration"));
    // It fades in rather than cuts in.
    let (l, _) = rig.run_to(3.5 + 1.0);
    assert!(l > 0.05 && l < 0.95, "fading in: {l}");
    let (l, r) = rig.run_to(3.5 + 2.5);
    assert!(full(l) && silent(r), "{l} {r}");
}
