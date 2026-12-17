//! Voice-over (ENG-AUD, Voice-over): loads the voice clips the dialogue runtime wants, answers
//! their cooked lengths through [`VoiceClips`], and plays the clips the runtime starts, from
//! their speakers, on the voice bus. It runs in step 6 of the frame sequence before the audio
//! flush. The runtime reads only cooked lengths from it, never playback, so a line lasts its
//! clip's length whether or not an output device works (ENG-AUD-001, ENG-AUD-002).

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use mudwright_assets::{AssetRef, AssetState, Assets, OwningHandle, Priority};
use mudwright_audio::{
    Audio, Bus, Distances, Placement, Play, SoundSource, VoiceClass, VoiceHandle,
};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};

use crate::animation::{Animation, socket_transform};
use crate::dialogue::{Clip, Cue, LineVoice, VoiceClips};
use crate::stream::{Resolved, Streaming};

/// The root name of the game's content root, under which its clips lie (ENG-LOC, Voice clips
/// and language packages).
pub use mudwright_content::GAME_ROOT;

/// The socket a speaker's lines play from, if its skeleton has one.
pub const HEAD_SOCKET: &str = "head";

/// How far above its origin a speaker without a head socket speaks, in metres.
pub const HEAD_HEIGHT: f32 = 1.6;

/// The distances of voice clips; game settings (ENG-AUD, Voice-over).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceSettings {
    /// A conversation line's.
    pub line: Distances,
    /// A bark's.
    pub bark: Distances,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            line: Distances {
                min: 2.0,
                max: 20.0,
            },
            bark: Distances {
                min: 3.0,
                max: 30.0,
            },
        }
    }
}

/// The logical path of a line's clip in a voice language.
pub fn clip_path(language: &str, tag: &str) -> String {
    format!("voice/{language}/{GAME_ROOT}/{tag}")
}

/// A wanted clip: its load, and how long it has been wanted.
struct Held {
    handle: Option<OwningHandle>,
    age: Duration,
}

/// A playing clip and the speaker it follows.
struct Playing {
    tag: String,
    by: Option<u64>,
    bark: bool,
    voice: VoiceHandle,
    speaker: Option<Entity>,
    at: Vec3,
}

/// A started clip's load, kept for its cooked length of frame time while it isn't paused or
/// held, so that a streamed clip keeps its detail parts while it plays. When it goes never
/// depends on playback, so neither does whether a clip wanted again is still loaded
/// (ENG-AUD-001).
struct Kept {
    tag: String,
    by: Option<u64>,
    bark: bool,
    left: Duration,
    paused: bool,
    _handle: OwningHandle,
}

impl Kept {
    fn cued(&self, voice: &LineVoice) -> bool {
        self.tag == voice.tag
            && self.bark == voice.bark
            && voice.by.is_none_or(|by| self.by == Some(by))
    }
}

/// Loads, answers, and plays voice clips, in step 6 before the audio flush.
pub struct VoiceOver {
    settings: VoiceSettings,
    language: Option<String>,
    answered: Option<String>,
    held: HashMap<String, Held>,
    playing: Vec<Playing>,
    kept: Vec<Kept>,
    read_delay: Duration,
}

impl VoiceOver {
    /// No voice language, so no clips, until [`Self::set_language`].
    pub fn new(settings: VoiceSettings) -> Self {
        Self {
            settings,
            language: None,
            answered: None,
            held: HashMap::new(),
            playing: Vec::new(),
            kept: Vec::new(),
            read_delay: Duration::ZERO,
        }
    }

    /// Sets the voice language by its language tag; without one, lines play no clips. Clips
    /// already wanted load again in the new language.
    pub fn set_language(&mut self, language: Option<&str>) {
        self.language = language.map(str::to_owned);
    }

    /// The voice language's tag, `None` for no clips.
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    /// Test hook: a clip counts as loading until `delay` of frame time after it was first
    /// wanted, as when its first read is slow (ENG-AUD-047).
    pub fn set_read_delay(&mut self, delay: Duration) {
        self.read_delay = delay;
    }

    /// Requests the clips the runtime wants, at urgent priority, and answers each one's state;
    /// starts, stops, pauses, and resumes the clips the runtime cued; and moves playing clips
    /// to their speakers.
    /// `factor` is the frame's interpolation factor, and `dt` its real time.
    pub fn update(
        &mut self,
        world: &World,
        streaming: &Streaming,
        factor: f32,
        dt: Duration,
        assets: &mut Assets,
        audio: &mut Audio,
    ) {
        let Some(mut clips) = world.try_resource_mut::<VoiceClips>() else {
            return;
        };
        if self.answered != self.language {
            for tag in self.held.keys() {
                clips.forget(tag);
            }
            self.held.clear();
            self.answered.clone_from(&self.language);
        }
        let wanted: BTreeSet<String> = clips.wanted().into_iter().map(str::to_owned).collect();
        self.held.retain(|tag, _| {
            let keep = wanted.contains(tag);
            if !keep {
                clips.forget(tag);
            }
            keep
        });
        for tag in &wanted {
            let held = match self.held.get_mut(tag) {
                Some(held) => {
                    held.age += dt;
                    held
                }
                None => {
                    let handle = self.language.as_deref().and_then(|language| {
                        let path = AssetRef::parse(&clip_path(language, tag)).ok()?;
                        Some(assets.request_optional(&path, Priority::Urgent))
                    });
                    self.held.entry(tag.clone()).or_insert(Held {
                        handle,
                        age: Duration::ZERO,
                    })
                }
            };
            let clip = if held.age < self.read_delay {
                Clip::Loading
            } else {
                answer(assets, held.handle.as_ref())
            };
            clips.answer(tag, clip);
        }
        let voices = clips.take_voices();
        drop(clips);
        self.follow(world, factor, audio);
        // Frame time passes for kept clips unless world sounds are held, as in Hold.
        let passed = if audio.mode().hold_world {
            Duration::ZERO
        } else {
            dt
        };
        self.kept.retain_mut(|k| {
            if !k.paused {
                k.left = k.left.saturating_sub(passed);
            }
            !k.left.is_zero()
        });
        for voice in voices {
            if voice.cue == Cue::Play {
                self.start(world, streaming, factor, voice, assets, audio);
                continue;
            }
            match voice.cue {
                Cue::Stop => self.kept.retain(|k| !k.cued(&voice)),
                Cue::Pause | Cue::Resume => {
                    for k in self.kept.iter_mut().filter(|k| k.cued(&voice)) {
                        k.paused = voice.cue == Cue::Pause;
                    }
                }
                Cue::Play => {}
            }
            for p in &self.playing {
                if p.tag == voice.tag
                    && p.bark == voice.bark
                    && voice.by.is_none_or(|by| p.by == Some(by))
                {
                    match voice.cue {
                        Cue::Stop => audio.stop(p.voice),
                        Cue::Pause => audio.set_paused(p.voice, true),
                        Cue::Resume => audio.set_paused(p.voice, false),
                        Cue::Play => {}
                    }
                }
            }
        }
    }

    /// The clips playing, as of the last update.
    pub fn playing(&self) -> Vec<VoiceHandle> {
        self.playing.iter().map(|p| p.voice).collect()
    }

    /// Drops clips that ended, and moves the others to where their speakers are drawn,
    /// stopping those whose speaker is gone.
    fn follow(&mut self, world: &World, factor: f32, audio: &mut Audio) {
        self.playing.retain_mut(|p| {
            if !audio.is_live(p.voice) {
                return false;
            }
            let Some(speaker) = p.speaker else {
                return true;
            };
            match speaker_point(world, speaker, factor) {
                Some(at) => {
                    if at != p.at {
                        p.at = at;
                        audio.set_position(p.voice, at);
                    }
                    true
                }
                None => {
                    audio.stop(p.voice);
                    false
                }
            }
        });
    }

    /// Plays a clip the runtime started: a conversation line from its speaker, or without a
    /// position if the speaker isn't known; a bark from its NPC, or not at all.
    fn start(
        &mut self,
        world: &World,
        streaming: &Streaming,
        factor: f32,
        voice: LineVoice,
        assets: &Assets,
        audio: &mut Audio,
    ) {
        let Some(handle) = self.held.get(&voice.tag).and_then(|h| h.handle.clone()) else {
            return;
        };
        let Some(source) = SoundSource::of_asset(assets, handle.id()) else {
            return;
        };
        let speaker = voice.by.and_then(|id| match streaming.resolve(id) {
            Resolved::Live(e) if world.is_alive(e) => Some(e),
            _ => None,
        });
        let at = speaker.and_then(|e| speaker_point(world, e, factor));
        let (class, distances) = if voice.bark {
            (VoiceClass::Bark, self.settings.bark)
        } else {
            (VoiceClass::Line, self.settings.line)
        };
        let placement = match at {
            Some(at) => Placement::At(at, distances),
            None if voice.bark => return,
            None => Placement::Flat,
        };
        let play = Play {
            class,
            bus: Bus::Voice,
            placement,
            ..Play::default()
        };
        let length = Duration::from_secs_f64(source.seconds());
        let handle_voice = audio.play(source, play);
        if voice.bark {
            audio.set_owner(handle_voice, speaker.map(Entity::to_bits));
        }
        self.kept.push(Kept {
            tag: voice.tag.clone(),
            by: voice.by,
            bark: voice.bark,
            left: length,
            paused: false,
            _handle: handle,
        });
        self.playing.push(Playing {
            tag: voice.tag,
            by: voice.by,
            bark: voice.bark,
            voice: handle_voice,
            speaker,
            at: at.unwrap_or(Vec3::ZERO),
        });
    }
}

/// What a wanted clip's load says: loading, its cooked length, or none for a clip that
/// doesn't exist or failed, which the assets crate reported once (ENG-AUD, Hot reload and
/// failures).
fn answer(assets: &Assets, handle: Option<&OwningHandle>) -> Clip {
    let Some(id) = handle.map(OwningHandle::id) else {
        return Clip::Missing;
    };
    match assets.state(id) {
        AssetState::Loading => Clip::Loading,
        AssetState::Failed(_) => Clip::Missing,
        AssetState::Ready => match SoundSource::of_asset(assets, id) {
            Some(source) if assets.error(id).is_none() && source.frames() > 0 => {
                Clip::Ready(Duration::from_secs_f64(source.seconds()))
            }
            _ => Clip::Missing,
        },
    }
}

/// Where a speaker speaks from this frame: its head socket if its skeleton has one, else
/// [`HEAD_HEIGHT`] above its origin; `None` once it is gone.
fn speaker_point(world: &World, entity: Entity, factor: f32) -> Option<Vec3> {
    let t = crate::extract::drawn(world, entity, factor)
        .or_else(|| world.get::<Transform>(entity).map(|t| *t))?;
    let head = world
        .try_resource_mut::<Animation>()
        .and_then(|mut anim| socket_transform(world, &mut anim, entity, HEAD_SOCKET));
    Some(match head {
        Some(s) => t.translation + t.rotation * (s.translation * t.scale),
        None => t.translation + Vec3::Y * HEAD_HEIGHT,
    })
}

#[cfg(test)]
mod tests;
