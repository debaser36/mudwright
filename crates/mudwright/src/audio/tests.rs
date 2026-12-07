use mudwright_audio::AudioMode;

use super::*;
use crate::states::{LoadTarget, Request, RequestKind, StateDecl, Target};

fn go(s: &mut States, to: StateId) {
    s.resolve(vec![Request::to(to, "test").0]);
    assert_eq!(s.current(), to);
}

/// Boot, Main menu, Loading a new game, then Play.
fn in_play(s: &mut States) {
    go(s, StateId::MAIN_MENU);
    let (r, _) = Request::to(StateId::LOADING, "test");
    s.resolve(vec![r.with_payload(LoadTarget::NewGame)]);
    go(s, StateId::PLAY);
}

/// Hold, as the facade requests it for a teleport into an unloaded area.
fn hold(s: &mut States) {
    s.set_surroundings_missing(true);
    s.resolve(vec![
        Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade").0,
    ]);
    assert_eq!(s.current(), StateId::HOLD);
}

fn mode(s: &States) -> AudioMode {
    audio_mode(s, true, &AudioStateSettings::default(), false)
}

const PLAYS: AudioMode = AudioMode {
    hold_world: false,
    music: 1.0,
    muted: false,
};

const HELD: AudioMode = AudioMode {
    hold_world: true,
    music: 1.0,
    muted: false,
};

// req: ENG-AUD-020, ENG-AUD-021
#[test]
fn paused_and_hold_hold_world_sounds_and_keep_music_and_beds_playing() {
    let mut s = States::new();
    in_play(&mut s);
    assert_eq!(mode(&s), PLAYS);
    go(&mut s, StateId::PAUSED);
    assert_eq!(mode(&s), HELD);
    s.resolve(vec![Request::resume("test").0]);
    assert_eq!(mode(&s), PLAYS);
    hold(&mut s);
    assert_eq!(mode(&s), HELD);
    s.set_surroundings_missing(false);
    s.end_hold();
    assert_eq!(s.current(), StateId::PLAY);
    assert_eq!(mode(&s), PLAYS);

    // Music is lowered in Paused by the game's setting, and only there.
    let lowered = AudioStateSettings {
        paused_music_db: 6.0,
        ..AudioStateSettings::default()
    };
    go(&mut s, StateId::PAUSED);
    let paused = audio_mode(&s, true, &lowered, false);
    assert!(
        (20.0 * paused.music.log10() + 6.0).abs() < 1e-4,
        "{paused:?}"
    );
    s.resolve(vec![Request::resume("test").0]);
    hold(&mut s);
    assert_eq!(audio_mode(&s, true, &lowered, false), HELD);
}

#[test]
fn a_games_state_plays_like_play_if_it_runs_ticks_and_like_hold_if_not() {
    let mut s = States::new();
    let mut ticking = StateDecl::new("cutscene", true);
    ticking.world_required = true;
    let cutscene = s.register(ticking);
    let mut still = StateDecl::new("photo", false);
    still.world_required = true;
    let photo = s.register(still);
    s.allow("play", "cutscene");
    s.allow("play", "photo");
    s.allow("cutscene", "play");
    in_play(&mut s);
    go(&mut s, cutscene);
    assert_eq!(mode(&s), PLAYS);
    go(&mut s, StateId::PLAY);
    go(&mut s, photo);
    assert_eq!(mode(&s), HELD);
}

#[test]
fn without_a_world_nothing_is_held_so_menu_sounds_play() {
    let mut s = States::new();
    assert_eq!(mode(&s), PLAYS, "boot");
    go(&mut s, StateId::MAIN_MENU);
    assert_eq!(mode(&s), PLAYS, "main menu");
}

// req: ENG-AUD-048
#[test]
fn edit_plays_world_sounds_and_beds_and_music_only_with_the_toggle_on() {
    let mut s = States::new();
    go(&mut s, StateId::MAIN_MENU);
    go(&mut s, StateId::EDIT);
    let settings = AudioStateSettings::default();
    assert_eq!(
        audio_mode(&s, true, &settings, false),
        AudioMode {
            music: 0.0,
            ..PLAYS
        }
    );
    assert_eq!(audio_mode(&s, true, &settings, true), PLAYS);
}

// req: ENG-AUD-022
#[test]
fn losing_focus_mutes_unless_the_players_setting_keeps_audio_playing() {
    let mut s = States::new();
    in_play(&mut s);
    let settings = AudioStateSettings::default();
    assert!(!settings.play_unfocused, "muting is the default");
    assert_eq!(
        audio_mode(&s, false, &settings, false),
        AudioMode {
            muted: true,
            ..PLAYS
        }
    );
    assert_eq!(audio_mode(&s, true, &settings, false), PLAYS);
    let keep = AudioStateSettings {
        play_unfocused: true,
        ..settings
    };
    assert_eq!(audio_mode(&s, false, &keep, false), PLAYS);
    // Muting changes nothing else.
    go(&mut s, StateId::PAUSED);
    assert_eq!(
        audio_mode(&s, false, &settings, false),
        AudioMode {
            muted: true,
            ..HELD
        }
    );
}

/// A looping sound of a constant level 0.5 in both channels through the real mixer, its mode
/// set each frame of 1/60 s from `audio_mode` and the window's focus, as step 6 sets it.
struct Output {
    audio: mudwright_audio::Audio,
    mixer: mudwright_audio::Mixer,
    states: States,
    settings: AudioStateSettings,
}

impl Output {
    fn new(settings: AudioStateSettings) -> Self {
        use mudwright_audio::{Audio, MixConfig, Play, SoundData};
        let (mut audio, mixer) = Audio::open(MixConfig::default());
        let sound = std::sync::Arc::new(SoundData::new(48_000, 2, vec![16_384; 9_600]).unwrap());
        audio.play(
            sound,
            Play {
                looping: true,
                ..Play::default()
            },
        );
        let mut states = States::new();
        in_play(&mut states);
        Self {
            audio,
            mixer,
            states,
            settings,
        }
    }

    /// `seconds` of frames with the window focused or not; the output.
    fn run(&mut self, seconds: f64, focused: bool) -> Vec<f32> {
        let frames = (seconds * 60.0).round() as usize;
        let mut out = vec![0.0; frames * 800 * 2];
        for chunk in out.chunks_mut(800 * 2) {
            let mode = audio_mode(&self.states, focused, &self.settings, false);
            self.audio.set_mode(mode);
            self.audio.flush(1.0 / 60.0);
            self.mixer.mix(chunk);
        }
        out
    }
}

/// The last 0.1 s of an output.
fn tail(out: &[f32]) -> &[f32] {
    &out[out.len() - 4_800 * 2..]
}

fn peak_dbfs(out: &[f32]) -> f32 {
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    20.0 * peak.max(1e-12).log10()
}

// req: ENG-AUD-022
#[test]
fn unfocusing_the_window_silences_the_output_within_100_ms_unless_the_setting_keeps_it() {
    // At default settings: below -90 dBFS from 100 ms after focus is lost, and back on
    // refocusing.
    let mut o = Output::new(AudioStateSettings::default());
    let before = peak_dbfs(tail(&o.run(0.5, true)));
    assert!(
        (before - 20.0 * 0.5f32.log10()).abs() < 0.01,
        "{before} dBFS"
    );
    let unfocused = o.run(0.5, false);
    let peak = peak_dbfs(&unfocused[(0.1 * 48_000.0) as usize * 2..]);
    assert!(peak < -90.0, "{peak} dBFS unfocused");
    let refocused = o.run(0.5, true);
    let after = peak_dbfs(tail(&refocused));
    assert!((after - before).abs() <= 0.5, "{after} dBFS refocused");

    // With the setting changed: within 0.5 dB throughout, in windows of 10 ms.
    let keep = AudioStateSettings {
        play_unfocused: true,
        ..AudioStateSettings::default()
    };
    let mut o = Output::new(keep);
    let before = peak_dbfs(tail(&o.run(0.5, true)));
    let unfocused = o.run(1.0, false);
    for (i, w) in unfocused.as_chunks::<{ 480 * 2 }>().0.iter().enumerate() {
        let level = peak_dbfs(w);
        assert!((level - before).abs() <= 0.5, "window {i}: {level} dBFS");
    }
}
