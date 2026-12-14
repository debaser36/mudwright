//! The world's audio over the session: it starts over at a load (ENG-AUD, Saves and edit mode),
//! and a streamed track plays on through Hold and Paused (ENG-AUD, Application states). After
//! each frame of the harness, step 6 runs the world layer's audio over the session's world,
//! flushes, and mixes the frame's output.

use mudwright_audio::{
    Audio, Bus, Distances, EventSound, Listener, MixConfig, Mixer, Sound, SoundData, SoundEvent,
    SoundSource,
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
    /// Whether step 6 sets the state's audio mode, with the editor's music toggle.
    mode: bool,
}

impl Kit {
    /// The kit, with the new-game start in the far place.
    fn new(dir: &Dir) -> Self {
        Self::starting_at(dir, 2000.0)
    }

    /// The kit, with the new-game start at `start` m along X.
    fn starting_at(dir: &Dir, start: f32) -> Self {
        let h = Harness::new(&content(), start, &[], &[]);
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
            mode: false,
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
        if self.mode {
            #[cfg(feature = "editor")]
            let toggle = s.editor_music();
            #[cfg(not(feature = "editor"))]
            let toggle = false;
            self.audio.set_mode(crate::audio::audio_mode(
                &self.h.runner.states,
                true,
                &crate::audio::AudioStateSettings::default(),
                toggle,
            ));
        }
        let music = &self.music;
        self.world_audio.update(
            &s.world,
            s.regions().map(|r| r.streaming()),
            1.0,
            &mut self.audio,
            dt,
            &mut |path| music.get(path).cloned().map(Into::into),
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

#[cfg(feature = "editor")]
impl Kit {
    /// Enters Edit from the main menu, at the new-game start in the far place, with step 6
    /// setting the audio mode.
    fn edit(&mut self) {
        self.mode = true;
        self.h.runner.request(Request::to(StateId::EDIT, "test").0);
        self.until(500, |k| {
            k.h.state() == StateId::EDIT && k.h.session.borrow().surroundings_loaded()
        });
    }
}

// req: ENG-AUD-048
#[cfg(feature = "editor")]
#[test]
fn in_edit_an_emitter_plays_and_music_only_with_the_editors_music_toggle_on() {
    let dir = Dir::new();
    let mut kit = Kit::new(&dir);
    kit.edit();
    assert!(!kit.h.session.borrow().editor_music(), "off by default");
    // Home, 3 m from the looping brook, which is straight ahead, so it plays in both
    // channels alike.
    kit.h
        .session
        .borrow_mut()
        .set_editor_camera(Vec3::new(-3.0, 0.0, 3.0));
    kit.until(1_000, |k| !k.world_audio.emitters.voices().is_empty());
    let out = kit.run(3.0);
    assert_eq!(kit.world_audio.music.current(), Some("exploration"));
    // Exploration, in the left channel, is silent.
    let (l, r) = last(&out);
    assert!(r < -0.05, "the brook plays: {r}");
    assert!((l - r).abs() < 1e-3, "no music: {l} {r}");
    kit.h.session.borrow_mut().set_editor_music(true);
    let (l, r) = last(&kit.run(3.0));
    assert!(r < -0.05, "the brook plays on: {r}");
    assert!((l - r - 1.0).abs() < 1e-3, "exploration plays: {l} {r}");
    kit.h.session.borrow_mut().set_editor_music(false);
    let (l, r) = last(&kit.run(3.0));
    assert!((l - r).abs() < 1e-3, "no music again: {l} {r}");
}

// req: ENG-AUD-036
#[cfg(feature = "editor")]
#[test]
fn stopping_a_play_test_during_combat_music_and_an_emitter_stops_them_and_fades_in_exploration() {
    let dir = Dir::new();
    // The new-game start is home, by the looping brook.
    let mut kit = Kit::starting_at(&dir, 0.0);
    kit.edit();
    kit.h.session.borrow_mut().set_editor_music(true);
    kit.set_combat(false);
    // The camera is in the far place, where the stop brings it back to.
    kit.h
        .session
        .borrow_mut()
        .set_editor_camera(Vec3::new(2000.0, 0.0, 0.0));
    kit.until(1_000, |k| k.h.session.borrow().surroundings_loaded());
    kit.h
        .session
        .borrow_mut()
        .start_play_test(crate::session::PlayStart::NewGameStart)
        .unwrap();
    kit.until(1_000, |k| {
        k.h.state() == StateId::PLAY && !k.world_audio.emitters.voices().is_empty()
    });

    // In combat.
    kit.set_combat(true);
    let (l, r) = last(&kit.run(3.0));
    assert_eq!(kit.world_audio.music.current(), Some("combat"));
    assert!(
        r > 0.5 && l < -0.05,
        "combat music and the brook play: {l} {r}"
    );
    let brook = kit.world_audio.emitters.voices();
    assert!(brook.iter().all(|&v| kit.audio.is_live(v)));

    // The stop restores the snapshot, without combat and with the camera far from the brook.
    // The restore's first frame stops every voice from before it.
    kit.h.runner.request(Request::to(StateId::EDIT, "stop").0);
    kit.frame();
    assert_eq!(kit.h.state(), StateId::EDIT);
    let mut out = kit.frame();
    assert!(brook.iter().all(|&v| !kit.audio.is_live(v)));
    let (l, _) = last(&out);
    assert!(
        (0.0..0.05).contains(&l),
        "exploration fades in rather than cuts in: {l}"
    );
    out.extend(kit.run(3.0));
    // Nothing from before the stop is heard: no combat music in the right channel and no
    // brook below zero, only exploration fading in.
    assert!(
        out.chunks(2).all(|f| f[0] >= -1e-4 && f[1].abs() < 1e-4),
        "a voice from before the stop is heard"
    );
    assert_eq!(kit.world_audio.music.current(), Some("exploration"));
    assert!(kit.world_audio.emitters.voices().is_empty());
    let (l, r) = last(&out);
    assert!((l - 1.0).abs() < 1e-3 && r.abs() < 1e-4, "{l} {r}");
}

/// The streamed track's logical path.
const TRACK: &str = "music/stream";

/// The far place's scenery assets, each its own texture, which the teleport's Hold waits
/// for.
const AREA_ASSETS: usize = 1_000;

/// Textures of 10 detail parts each, whose 1,000 parts a background wish list asks for.
const DETAIL_TEXTURES: usize = 100;

/// Output samples of 10 ms at 48 kHz in stereo.
const WINDOW: usize = 960;

/// A track that always may play, fading in over 0.25 s.
const STREAM_TRACK: &str = r#"
[[music_track]]
id = "stream"
sound = "music/stream"
fade = 0.25
"#;

/// A mono 48 kHz WAV of a 400 Hz tone at the full level, `seconds` long.
fn tone_wav(seconds: u32) -> Vec<u8> {
    let frames = 48_000 * seconds;
    let data = frames * 2;
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&48_000u32.to_le_bytes());
    out.extend_from_slice(&96_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for i in 0..frames {
        let phase = std::f32::consts::TAU * 400.0 * i as f32 / 48_000.0;
        let sample = (FULL * 32_767.0 * phase.sin()) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// The 12 s tone, cooked by the sound kind: over 10 s, so it streams in 2 s detail parts.
fn streamed_track() -> CookedAsset {
    let kind = mudwright_audio::sound_kind();
    let wav = tone_wav(12);
    let input = mudwright_assets::CookInput {
        bytes: &wav,
        file: std::path::Path::new("music/stream.wav"),
        settings: &kind.settings,
    };
    let cooked = (kind.cook)(&input, &|_| None).unwrap();
    let parts = cooked.assets.into_iter().next().unwrap().parts;
    assert!(parts.len() > 5, "the track cooks streamed");
    CookedAsset {
        id: AssetId::of(TRACK),
        name: TRACK.to_owned(),
        kind: KindId::of(mudwright_audio::SOUND_KIND),
        parts,
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: true,
    }
}

/// A texture with `details` detail parts.
fn texture(name: &str, details: usize) -> CookedAsset {
    CookedAsset {
        id: AssetId::of(name),
        name: name.to_owned(),
        kind: KindId::of("texture"),
        parts: (0..=details).map(|p| vec![p as u8; 64]).collect(),
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: true,
    }
}

/// Home at the origin, and a far place whose scenery holds every area asset.
fn streaming_content() -> String {
    let scenery: Vec<String> = (0..AREA_ASSETS)
        .map(|i| format!("{{ position = [2000, 0, 0], asset = \"area/t{i}\" }}"))
        .collect();
    format!(
        "{}[[place]]\nid = \"far\"\nregion = \"vale\"\nscenery = [{}]\nentities = []\n\n",
        place("home", 0.0, "", "tex/a", ""),
        scenery.join(", ")
    )
}

/// How a frame relates to real time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pace {
    /// It lasts at least 1/60 s of real time, as the frame pacer's frames do, so reads that
    /// take time take it against the output.
    Real,
    /// Every job submitted before it has finished when it starts.
    KeepUp,
}

/// The harness with the streamed track and the textures, both audio halves, and the world
/// layer's audio, run as the facade's step 6 runs it, streaming included.
struct Streamed {
    h: Harness,
    audio: Audio,
    mixer: Mixer,
    world_audio: WorldAudio,
    /// The track and the textures with detail parts, held as their subsystems hold them.
    _held: Vec<mudwright_assets::OwningHandle>,
}

impl Streamed {
    fn new() -> Self {
        let mut packaged = vec![streamed_track()];
        packaged.extend((0..AREA_ASSETS).map(|i| texture(&format!("area/t{i}"), 0)));
        packaged.extend((0..DETAIL_TEXTURES).map(|i| texture(&format!("detail/t{i}"), 10)));
        let h = Harness::with_packaged(&streaming_content(), 0.0, packaged);
        let (audio, mixer) = Audio::open(MixConfig::default());
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let v = validate(
            &[("m.toml".to_owned(), STREAM_TRACK.to_owned())],
            &kinds,
            &LogicRegistry::new(),
        );
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let mut world_audio = WorldAudio::new();
        world_audio
            .music
            .set_tracks(tracks(v.entries.values(), MUSIC_TRACK_KIND));
        let held = {
            let mut s = h.session.borrow_mut();
            let names = std::iter::once(TRACK.to_owned())
                .chain((0..DETAIL_TEXTURES).map(|i| format!("detail/t{i}")));
            names
                .map(|n| {
                    let r = mudwright_assets::AssetRef::parse(&n).unwrap();
                    s.assets.request(&r, mudwright_assets::Priority::Urgent)
                })
                .collect()
        };
        Self {
            h,
            audio,
            mixer,
            world_audio,
            _held: held,
        }
    }

    /// One harness frame, then step 6: the world layer's audio with the listener at the
    /// focus, the state's audio mode, streaming, and the flush; the frame's output.
    fn frame(&mut self, pace: Pace) -> Vec<f32> {
        let start = std::time::Instant::now();
        if pace == Pace::KeepUp {
            let mut s = self.h.session.borrow_mut();
            let pending = s.pool.pending();
            if pending > 0 {
                s.pool.wait_for_results(pending);
            }
        }
        self.h.frame();
        let dt = self.h.frame_time.as_secs_f64();
        {
            let s = self.h.session.borrow();
            self.audio.set_listener(Listener {
                position: s.focus_position(),
                ..Listener::default()
            });
            self.audio.set_mode(crate::audio::audio_mode(
                &self.h.runner.states,
                true,
                &crate::audio::AudioStateSettings::default(),
                false,
            ));
            let assets = &s.assets;
            self.world_audio.update(
                &s.world,
                s.regions().map(|r| r.streaming()),
                1.0,
                &mut self.audio,
                dt,
                &mut |path| {
                    let id = mudwright_assets::AssetRef::parse(path).ok()?.id();
                    SoundSource::of_asset(assets, id)
                },
            );
        }
        self.audio.stream(&mut self.h.session.borrow_mut().assets);
        self.audio.flush(dt);
        let mut out = vec![0.0; FRAMES * 2];
        self.mixer.mix(&mut out);
        if pace == Pace::Real
            && let Some(rest) = TICK.checked_sub(start.elapsed())
        {
            std::thread::sleep(rest);
        }
        out
    }

    /// Frames for `seconds`; their output.
    fn run(&mut self, pace: Pace, seconds: f64) -> Vec<f32> {
        let frames = (seconds * 60.0).round() as usize;
        (0..frames).flat_map(|_| self.frame(pace)).collect()
    }

    /// The detail parts of the textures loaded so far.
    fn details_loaded(&self) -> usize {
        let s = self.h.session.borrow();
        (0..DETAIL_TEXTURES)
            .flat_map(|t| (1..=10).map(move |p| (t, p)))
            .filter(|&(t, p)| {
                s.assets
                    .detail(AssetId::of(&format!("detail/t{t}")), p)
                    .is_some()
            })
            .count()
    }
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Asserts that every 10 ms window of `out` has the track at `level`, within 10%.
fn no_gap(out: &[f32], level: f32, what: &str) {
    for (i, w) in out.as_chunks::<WINDOW>().0.iter().enumerate() {
        let r = rms(w);
        assert!(
            (r - level).abs() <= level * 0.1,
            "{what}: window {i} ({} ms) has the track at {r}, not {level}",
            i * 10
        );
    }
}

// req: ENG-AUD-020, ENG-ASSET-045
#[test]
fn a_streamed_track_plays_on_without_a_gap_through_a_hold_beside_urgent_loads_and_a_pause() {
    let mut k = Streamed::new();
    let track = AssetId::of(TRACK);
    for _ in 0..100 {
        if k.h.session.borrow().assets.state(track) == mudwright_assets::AssetState::Ready {
            break;
        }
        k.frame(Pace::KeepUp);
    }
    k.h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    for _ in 0..500 {
        if k.h.state() == StateId::PLAY {
            break;
        }
        k.frame(Pace::KeepUp);
    }
    k.run(Pace::KeepUp, 0.5);
    let before = k.run(Pace::Real, 0.5);
    assert_eq!(k.world_audio.music.current(), Some("stream"));
    let level = rms(&before[before.len() - WINDOW..]);
    assert!(level > 0.2, "the track plays: {level}");

    // A texture wish list of 1,000 parts at background, slow reads from here on, and a
    // teleport into the far place, whose 1,000 assets Hold raises to urgent.
    {
        let mut s = k.h.session.borrow_mut();
        let list = s.assets.wish_list(mudwright_assets::Priority::Background);
        let wishes = (0..DETAIL_TEXTURES)
            .flat_map(|t| (1..=10).map(move |p| (AssetId::of(&format!("detail/t{t}")), p)))
            .collect();
        s.assets.set_wishes(list, wishes);
        s.assets.set_read_delay(Duration::from_millis(10));
        s.teleport(Vec3::new(2000.0, 0.0, 0.0));
    }
    let mut out = k.frame(Pace::Real);
    assert_eq!(k.h.state(), StateId::HOLD);
    {
        let s = k.h.session.borrow();
        let last = AssetId::of(&format!("area/t{}", AREA_ASSETS - 1));
        assert_eq!(
            s.assets.priority(last),
            Some(mudwright_assets::Priority::Urgent)
        );
        assert_eq!(s.assets.state(last), mudwright_assets::AssetState::Loading);
    }
    assert!(
        k.details_loaded() < 1_000,
        "the texture list is in progress"
    );
    let mut held = 1;
    while k.h.state() == StateId::HOLD {
        out.extend(k.frame(Pace::Real));
        held += 1;
        assert!(held < 3_000, "Hold never ended");
    }
    assert!(held >= 300, "Hold lasted only {held} frames");
    assert_eq!(k.h.state(), StateId::PLAY);
    out.extend(k.run(Pace::Real, 0.25));
    no_gap(&out, level, "the teleport");
    assert_eq!(k.world_audio.music.current(), Some("stream"));

    // A 5 s pause.
    k.h.session
        .borrow_mut()
        .assets
        .set_read_delay(Duration::ZERO);
    k.h.runner.request(Request::to(StateId::PAUSED, "test").0);
    let mut out = k.frame(Pace::KeepUp);
    assert_eq!(k.h.state(), StateId::PAUSED);
    out.extend(k.run(Pace::KeepUp, 5.0));
    assert_eq!(k.h.state(), StateId::PAUSED);
    no_gap(&out, level, "the pause");
}
