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
