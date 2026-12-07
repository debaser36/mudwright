//! Music that follows a real fight in the attack tests' yard: the ENG-AUD-018 tracks, the combat
//! track's condition combat's own `player_in_combat()`, while a test NPC is provoked into
//! fighting the player and stops calling it hostile.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use mudwright_audio::{Audio, MixConfig, Mixer, Sound, SoundData};
use mudwright_content::{KindRegistry, RunValue, validate};
use mudwright_core::math::Vec3;

use super::attack::tests::{Arena, PLAYER, arena};
use super::behavior::tests::hostility;
use crate::access::lend;
use crate::effects::{LogicFns, condition_holds};
use crate::music::{MUSIC_TRACK_KIND, Selector, tracks};
use crate::place::{NoBounds, register_world_kinds};

/// Output frames per tick of 1/60 s at 48 kHz.
const FRAMES: usize = 800;
/// The level of a track's test sound at full gain.
const FULL: f32 = 0.5;

const TRACKS: &str = r#"
[[music_track]]
id = "exploration"
sound = "music/exploration.ogg"

[[music_track]]
id = "combat"
sound = "music/combat.ogg"
priority = 10
condition = "player_in_combat()"
"#;

/// A looping stereo sound of a constant level in the left channel, or the right.
fn constant(left: bool) -> Sound {
    let level = (FULL * 32_768.0) as i16;
    let frame = if left { [level, 0] } else { [0, level] };
    Arc::new(SoundData::new(48_000, 2, frame.repeat(4_800)).unwrap())
}

/// The yard with a test NPC 6 m in front of the player, hostile to it while `hostile` says
/// so, and music selected from the yard's world: exploration in the left channel, combat in
/// the right. Each tick updates the selector, flushes, and mixes the tick's 1/60 s.
struct Yard {
    a: Arena,
    npc: u64,
    hostile: Rc<Cell<bool>>,
    fns: Rc<LogicFns>,
    audio: Audio,
    mixer: Mixer,
    sounds: BTreeMap<String, Sound>,
    selector: Selector,
    t: f64,
    out: Vec<f32>,
}

impl Yard {
    fn new() -> Self {
        let mut a = arena(&[("w", Vec3::new(0.0, 0.0, -6.0))], |_| {});
        let npc = a.id(a.dummy("w"));
        let hostile = Rc::new(Cell::new(false));
        let on = hostile.clone();
        hostility(&mut a, move |from, to| {
            on.get() && from == npc && to == PLAYER
        });
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let v = validate(
            &[("m.toml".to_owned(), TRACKS.to_owned())],
            &kinds,
            a.s.logic_registry(),
        );
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let mut selector = Selector::music();
        selector.set_tracks(tracks(v.entries.values(), MUSIC_TRACK_KIND));
        let (audio, mixer) = Audio::open(MixConfig::default());
        let mut sounds = BTreeMap::new();
        sounds.insert("music/exploration.ogg".to_owned(), constant(true));
        sounds.insert("music/combat.ogg".to_owned(), constant(false));
        Self {
            fns: a.s.fns(),
            a,
            npc,
            hostile,
            audio,
            mixer,
            sounds,
            selector,
            t: 0.0,
            out: vec![0.0; FRAMES * 2],
        }
    }

    /// One tick; the left and right levels at its end, as gains of the full level.
    fn tick(&mut self) -> (f32, f32) {
        self.a.s.tick();
        let (fns, sounds, selector, audio) =
            (&self.fns, &self.sounds, &mut self.selector, &mut self.audio);
        lend(&mut self.a.s.f.world, &mut self.a.s.f.streaming, |world| {
            selector.update(
                &|c| condition_holds(world, fns, c),
                &mut |path| sounds.get(path).cloned().map(Into::into),
                audio,
                1.0 / 60.0,
            );
        });
        self.audio.flush(1.0 / 60.0);
        self.mixer.mix(&mut self.out);
        self.t += 1.0 / 60.0;
        let last = &self.out[self.out.len() - 2..];
        (last[0] / FULL, last[1] / FULL)
    }

    /// Ticks for `seconds`; the levels at the end of the last.
    fn run(&mut self, seconds: f64) -> (f32, f32) {
        let mut levels = (0.0, 0.0);
        for _ in 0..(seconds * 60.0).round() as usize {
            levels = self.tick();
        }
        levels
    }

    /// The NPC calls the player hostile and knows it as an opponent at once.
    fn engage(&mut self) {
        self.hostile.set(true);
        let args = vec![RunValue::Entity(self.npc), RunValue::Entity(PLAYER)];
        self.a.s.effect("provoke", args);
    }

    fn in_combat(&mut self) -> bool {
        self.a.s.query("player_in_combat", Vec::new()) == RunValue::Bool(true)
    }

    /// The NPC stops calling the player hostile; ticks until combat with the player has
    /// ended, asserting that the combat track plays alone meanwhile.
    fn disengage(&mut self) {
        self.hostile.set(false);
        for _ in 0..8 {
            let (l, r) = self.tick();
            assert!(silent(l) && full(r), "at {:.2} s: {l} {r}", self.t);
            if !self.in_combat() {
                return;
            }
        }
        panic!("combat with the player didn't end");
    }
}

fn full(level: f32) -> bool {
    level > 0.999
}

fn silent(level: f32) -> bool {
    level.abs() < 1e-3
}

// req: ENG-AUD-018, ENG-AUD-044
#[test]
fn music_follows_a_real_fight_with_the_player_crossfading_on_engagement_and_5_s_after_it_ends() {
    let mut y = Yard::new();
    let (l, r) = y.run(3.0);
    assert!(full(l) && silent(r), "exploration plays alone: {l} {r}");
    assert!(!y.in_combat());

    // Engaging the NPC: combat plays alone within its fade time plus 0.5 s.
    y.engage();
    assert!(y.in_combat());
    let (l, r) = y.run(1.25);
    assert!(
        l > 0.05 && l < 0.95 && r > 0.05 && r < 0.95,
        "a crossfade: {l} {r}"
    );
    let (l, r) = y.run(2.5 - 1.25);
    assert!(silent(l) && full(r), "combat plays alone: {l} {r}");
    assert_eq!(y.selector.current(), Some("combat"));
    let (l, r) = y.run(2.0);
    assert!(silent(l) && full(r), "{l} {r}");
    assert!(y.in_combat(), "the fight goes on");

    // Combat ends and starts again 3 s later: the combat track plays throughout.
    y.disengage();
    for _ in 0..180 {
        let (l, r) = y.tick();
        assert!(silent(l) && full(r), "at {:.2} s: {l} {r}", y.t);
    }
    y.engage();
    for _ in 0..240 {
        let (l, r) = y.tick();
        assert!(silent(l) && full(r), "at {:.2} s: {l} {r}", y.t);
    }
    assert!(y.in_combat());

    // Combat ends for good: the crossfade starts 5 s ± 0.25 s after, and exploration then
    // plays alone.
    y.disengage();
    let ended = y.t;
    let started = loop {
        let (l, r) = y.tick();
        if !silent(l) || !full(r) {
            break y.t;
        }
        assert!(y.t < ended + 6.0, "no crossfade");
    };
    let after = started - ended;
    assert!(
        (after - 5.0).abs() <= 0.25,
        "the crossfade started {after:.3} s after combat ended"
    );
    let (l, r) = y.run(2.5);
    assert!(
        full(l) && silent(r),
        "exploration plays alone again: {l} {r}"
    );
    assert_eq!(y.selector.current(), Some("exploration"));
    assert!(!y.in_combat());
}
