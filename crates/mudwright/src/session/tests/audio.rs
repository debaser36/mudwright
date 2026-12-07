//! The world's audio starts over at a load (ENG-AUD, Saves and edit mode): after each frame of
//! the harness, step 6 runs the world layer's audio over the session's world, flushes, and
//! mixes the frame's output.

use mudwright_audio::{
    Audio, Bus, Distances, EventSound, Listener, MixConfig, Mixer, Sound, SoundData, SoundEvent,
};
use mudwright_content::RunValue;
use mudwright_world::music::{MUSIC_TRACK_KIND, tracks};
use mudwright_world::{BuildInfo, Declared, SaveStore, Slot, WorldAudio, WorldVars};

use super::*;

/// The level of a track's test sound, and of the emitter's with the other sign.
const FULL: f32 = 0.5;

/// Output frames of one harness frame at 48 kHz.
const FRAMES: usize = 800;

/// A looping stereo sound of a constant level in the left channel, or the right.
fn constant(left: bool) -> Sound {
    let level = (FULL * 32_768.0) as i16;
    let frame = if left { [level, 0] } else { [0, level] };
    Arc::new(SoundData::new(48_000, 2, frame.repeat(4_800)).unwrap())
}

/// Home, with a looping emitter 3 m left of the origin, and a far place with none; the
/// `combat` variable picks the music.
fn content() -> String {
    format!(
        "[[vars]]\nid = \"world\"\nvars = {{ combat = false }}\n\n[[sound_event]]\nid = \"brook\"\nsounds = [{{ sound = \"audio/brook.wav\" }}]\n\n[[place]]\nid = \"home\"\nregion = \"vale\"\nscenery = [{{ position = [0, 0, 0], asset = \"tex/a\" }}, {{ position = [-3, 0, 0], sound = {{ event = \"brook\" }} }}]\n\n{}",
        place("far", 2000.0, "", "tex/b", "")
    )
}

/// Exploration music in the left channel, and combat music in the right while `combat`
/// holds.
const TRACKS: &str = r#"
[[vars]]
id = "world"
vars = { combat = false }

[[music_track]]
id = "exploration"
sound = "music/exploration.ogg"

[[music_track]]
id = "combat"
sound = "music/combat.ogg"
priority = 10
condition = "vars.world.combat"
"#;

/// The harness, both audio halves, and the world layer's audio.
struct Kit {
    h: Harness,
    audio: Audio,
    mixer: Mixer,
    world_audio: WorldAudio,
    music: BTreeMap<String, Sound>,
}

impl Kit {
    fn new(dir: &Dir) -> Self {
        let h = Harness::new(&content(), 2000.0, &[], &[]);
        let build = BuildInfo {
            game_id: "testgame".to_owned(),
            save_version: 1,
            oldest_supported: 1,
        };
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build.clone(), 3),
            build,
            migrations: Vec::new(),
            variables: vec![Declared {
                name: "vars.world.combat".to_owned(),
                default: RunValue::Bool(false),
            }],
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        let (mut audio, mixer) = Audio::open(MixConfig::default());
        // The brook: a looping mono sound at the negative level, heard within 20 m.
        let brook = SoundData::new(48_000, 1, vec![-(FULL * 32_768.0) as i16; 24_000]).unwrap();
        audio.define_event(
            "brook",
            SoundEvent {
                sounds: vec![EventSound::new(Arc::new(brook))],
                bus: Bus::Ambience,
                spatial: Some(Distances {
                    min: 2.0,
                    max: 20.0,
                }),
                looping: true,
                ..SoundEvent::default()
            },
        );
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let v = validate(
            &[("m.toml".to_owned(), TRACKS.to_owned())],
            &kinds,
            &LogicRegistry::new(),
        );
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let mut world_audio = WorldAudio::new();
        world_audio
            .music
            .set_tracks(tracks(v.entries.values(), MUSIC_TRACK_KIND));
        let music = [
            ("music/exploration.ogg".to_owned(), constant(true)),
            ("music/combat.ogg".to_owned(), constant(false)),
        ]
        .into();
        Self {
            h,
            audio,
            mixer,
            world_audio,
            music,
        }
    }

    /// One harness frame, then step 6 with the listener at the focus; the frame's output.
    fn frame(&mut self) -> Vec<f32> {
        self.h.frame();
        let pending = self.h.session.borrow().pool.pending();
        if pending > 0 {
            self.h.session.borrow_mut().pool.wait_for_results(1);
        }
        let dt = self.h.frame_time.as_secs_f64();
        let s = self.h.session.borrow();
        self.audio.set_listener(Listener {
            position: s.focus_position(),
            ..Listener::default()
        });
        let music = &self.music;
        self.world_audio.update(
            &s.world,
            s.regions().map(|r| r.streaming()),
            1.0,
            &mut self.audio,
            dt,
            &mut |path| music.get(path).cloned(),
        );
        self.audio.flush(dt);
        let mut out = vec![0.0; FRAMES * 2];
        self.mixer.mix(&mut out);
        out
    }

    /// Frames for `seconds`; their output.
    fn run(&mut self, seconds: f64) -> Vec<f32> {
        let frames = (seconds * 60.0).round() as usize;
        (0..frames).flat_map(|_| self.frame()).collect()
    }

    /// Frames until `done`, at most `max`.
    fn until(&mut self, max: usize, done: impl Fn(&Self) -> bool) {
        for _ in 0..max {
            if done(self) {
                return;
            }
            self.frame();
        }
        panic!("not done after {max} frames, in {:?}", self.h.state());
    }

    fn set_combat(&self, combat: bool) {
        let mut vars = WorldVars::default();
        vars.0
            .insert("vars.world.combat".to_owned(), RunValue::Bool(combat));
        self.h.session.borrow_mut().world.insert_resource(vars);
    }
}

/// The left and right levels of an output's last frame, as gains of the full level.
fn last(out: &[f32]) -> (f32, f32) {
    let l = &out[out.len() - 2..];
    (l[0] / FULL, l[1] / FULL)
}

// req: ENG-AUD-036
#[test]
fn loading_a_save_during_combat_music_and_an_emitter_stops_them_and_fades_in_exploration() {
    let dir = Dir::new();
    let mut kit = Kit::new(&dir);
    kit.h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    kit.set_combat(false);
    kit.until(500, |k| k.h.state() == StateId::PLAY);
    let (l, r) = last(&kit.run(3.0));
    assert!(
        (l - 1.0).abs() < 1e-3 && r.abs() < 1e-4,
        "exploration: {l} {r}"
    );

    // A save far from the brook, with exploration music.
    kit.h
        .session
        .borrow_mut()
        .request_save(Slot::Quick, &kit.h.runner.states)
        .unwrap();
    let mut path = None;
    for _ in 0..300 {
        kit.frame();
        if let Some(o) = kit.h.session.borrow_mut().take_save_outcomes().pop() {
            path = Some(o.result.unwrap());
            break;
        }
    }
    let path = path.unwrap();

    // Home, by the looping brook, in combat.
    kit.h.session.borrow_mut().teleport(Vec3::ZERO);
    kit.until(1_000, |k| {
        k.h.state() == StateId::PLAY && !k.world_audio.emitters.voices().is_empty()
    });
    kit.set_combat(true);
    let out = kit.run(3.0);
    assert_eq!(kit.world_audio.music.current(), Some("combat"));
    let brook = kit.world_audio.emitters.voices();
    assert!(brook.iter().all(|&v| kit.audio.is_live(v)));
    let (l, _) = last(&out);
    assert!(
        l < -0.05,
        "the brook plays and exploration has faded out: {l}"
    );

    // The load. Its first frame stops every voice from before it.
    let checked = kit
        .h
        .session
        .borrow()
        .check(&std::fs::read(path).unwrap())
        .unwrap();
    kit.h.runner.request(
        Request::to(StateId::LOADING, "load screen")
            .0
            .with_payload(crate::states::LoadTarget::Save(Rc::new(checked))),
    );
    kit.frame();
    assert_eq!(kit.h.state(), StateId::LOADING);
    let after = kit.frame();
    assert!(brook.iter().all(|&v| !kit.audio.is_live(v)));
    let (l, _) = last(&after);
    assert!(
        (0.0..0.05).contains(&l),
        "exploration fades in rather than cuts in: {l}"
    );
    let mut out = after;
    while kit.h.state() != StateId::PLAY {
        out.extend(kit.frame());
    }
    out.extend(kit.run(2.5));
    // Nothing from before the load is heard after its first frame: no combat music in the
    // right channel and no brook below zero, only exploration fading in.
    assert!(
        out.chunks(2).all(|f| f[0] >= -1e-4 && f[1].abs() < 1e-4),
        "a voice from before the load is heard"
    );
    assert_eq!(kit.world_audio.music.current(), Some("exploration"));
    assert!(kit.world_audio.emitters.voices().is_empty());
    let (l, r) = last(&out);
    assert!((l - 1.0).abs() < 1e-3 && r.abs() < 1e-4, "{l} {r}");
}
