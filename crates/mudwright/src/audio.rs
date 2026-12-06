//! What audio plays in each application state, and while the window has no focus (ENG-AUD,
//! Application states). The facade sets the audio mode in step 6 of every frame.

use mudwright_audio::AudioMode;

use crate::states::{StateId, States};

/// The settings of what plays across application states.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioStateSettings {
    /// A game setting: how far music is lowered while Paused, in dB.
    pub paused_music_db: f32,
    /// A player setting: audio keeps playing while the window has no focus.
    pub play_unfocused: bool,
}

impl Default for AudioStateSettings {
    /// Music isn't lowered in Paused, and losing focus mutes.
    fn default() -> Self {
        Self {
            paused_music_db: 0.0,
            play_unfocused: false,
        }
    }
}

/// The audio mode of the current state. World sounds and voice-over are held while a world is
/// present and no ticks run, except in Edit, where sound emitters play; a game's own state
/// that runs no ticks plays like Hold. Music is lowered in Paused, and is off in Edit unless
/// `edit_music`, the editor's music toggle, is on. Without focus, everything is muted unless
/// the player's setting keeps it playing.
pub fn audio_mode(
    states: &States,
    focused: bool,
    settings: &AudioStateSettings,
    edit_music: bool,
) -> AudioMode {
    let state = states.current();
    let music = match state {
        StateId::EDIT if !edit_music => 0.0,
        StateId::PAUSED => 10f32.powf(-settings.paused_music_db.max(0.0) / 20.0),
        _ => 1.0,
    };
    AudioMode {
        hold_world: states.world_present() && !states.runs_ticks() && state != StateId::EDIT,
        music,
        muted: !focused && !settings.play_unfocused,
    }
}

#[cfg(test)]
mod tests;
