//! The world layer's audio in step 6 of the frame sequence (ENG-AUD, Overview): sound
//! emitters, the sounds the simulation queued, and music and ambience bed selection, started
//! over whenever the world's contents are replaced.

use mudwright_audio::{Audio, SoundSource};
use mudwright_content::CompiledCondition;
use mudwright_ecs::World;

use crate::effects::{LogicFns, condition_holds};
use crate::emitter::Emitters;
use crate::music::Selector;
use crate::sounds::Sounds;
use crate::stream::Streaming;

/// The world's emitters, queued sounds, music, and beds, played in step 6 before the audio
/// flush. Voice-over ([`crate::VoiceOver`]) and the listener's work ([`crate::Listening`])
/// run beside it.
#[derive(Debug)]
pub struct WorldAudio {
    /// The sound emitters.
    pub emitters: Emitters,
    /// The sounds and footsteps the simulation queued.
    pub sounds: Sounds,
    /// The music selector, whose tracks the caller sets.
    pub music: Selector,
    /// The ambience bed selector, whose beds the caller sets.
    pub beds: Selector,
    /// The world's replacement count at the last update.
    seen: Option<u64>,
}

impl Default for WorldAudio {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldAudio {
    /// No emitters or sounds, and selectors without tracks.
    pub fn new() -> Self {
        Self {
            emitters: Emitters::new(),
            sounds: Sounds::new(),
            music: Selector::music(),
            beds: Selector::beds(),
            seen: None,
        }
    }

    /// Step 6, with the listener already set on `audio`. A new game, a loaded save, and a
    /// restored edit-mode snapshot replace the world's contents; the first update after that
    /// stops every voice and starts the emitters, music, and beds over, so music and beds fade
    /// in (ENG-AUD, Saves and edit mode). Then, with a world loaded (`streaming`), it plays
    /// the emitters and the queued sounds, and selects music and beds: `factor` is the
    /// frame's interpolation factor, `elapsed` its real time in seconds, and `sound` gives a
    /// track's sound by logical path. A streamed track plays from its detail parts, which
    /// [`Audio::stream`] loads after this update, before the flush.
    pub fn update(
        &mut self,
        world: &World,
        streaming: Option<&Streaming>,
        factor: f32,
        audio: &mut Audio,
        elapsed: f64,
        sound: &mut dyn FnMut(&str) -> Option<SoundSource>,
    ) {
        let replaced = world.replacements();
        if self.seen.is_some_and(|seen| seen != replaced) {
            self.restart(world, audio);
        }
        self.seen = Some(replaced);
        let Some(streaming) = streaming else {
            return;
        };
        let listener = audio.listener().position;
        self.emitters
            .update(world, streaming, listener, factor, audio, elapsed);
        self.sounds.update(world, factor, audio);
        let default = LogicFns::default();
        let fns = world.try_resource::<LogicFns>();
        let fns = fns.as_deref().unwrap_or(&default);
        let holds = |c: &CompiledCondition| condition_holds(world, fns, c);
        self.music.update(&holds, sound, audio, elapsed);
        self.beds.update(&holds, sound, audio, elapsed);
    }

    /// Stops every voice and starts the world's audio over.
    fn restart(&mut self, world: &World, audio: &mut Audio) {
        audio.stop_all();
        self.emitters.restart(audio);
        self.sounds.restart(world, audio);
        self.music.restart(audio);
        self.beds.restart(audio);
    }
}
