//! The dialogue runtime's side of voice-over (ENG-AUD, Voice-over): the voice clips it wants
//! loaded, what the audio layer answers about them, and the clips it starts and stops. The
//! runtime reads only a clip's cooked length and whether it has loaded, never its playback
//! (ENG-AUD-001).

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use mudwright_ecs::World;

/// How long a line whose clip is still loading waits for it; after that, the line is paced by
/// its reading time and the clip doesn't play (ENG-AUD, Voice-over).
pub const CLIP_WAIT: Duration = Duration::from_millis(200);

/// The most voice cues the resource holds between two audio updates; it drops
/// those beyond them.
const QUEUED_VOICES: usize = 256;

/// What the audio layer knows of a line's voice clip in the voice language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clip {
    /// It is loading, or the audio layer hasn't answered yet.
    Loading,
    /// It has loaded: its cooked length.
    Ready(Duration),
    /// The line has none, or its clip failed: the line is paced by its reading time.
    Missing,
}

/// What happens to a line's voice clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    /// It starts, as its line does.
    Play,
    /// It stops early: a skip, a cut-off bark, or the conversation's end.
    Stop,
    /// It pauses where it is, as its line freezes.
    Pause,
    /// It resumes where it paused, as its line's time passes again.
    Resume,
}

/// A voice clip to start, stop, pause, or resume, sent by the dialogue runtime (ENG-DLG,
/// Running a conversation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineVoice {
    /// The line's tag.
    pub tag: String,
    /// What happens to it.
    pub cue: Cue,
    /// The speaker, by persistent ID, if it is known.
    pub by: Option<u64>,
    /// Whether it is a bark's clip, which plays as a world sound; else a conversation line's.
    pub bark: bool,
}

/// A voice clip's length in the voice language, by line tag, if the line has one.
pub type ClipLength = Box<dyn Fn(&str) -> Option<Duration>>;

/// Which runtime wants clips loaded.
#[derive(Debug, Clone, Copy)]
pub(super) enum Wanter {
    Conversation = 0,
    Barks = 1,
}

/// The world resource between the dialogue runtime and the audio layer's voice-over. A world
/// without it plays no clips, and its lines are paced by their reading time.
#[derive(Default)]
pub struct VoiceClips {
    wants: [Vec<String>; 2],
    known: HashMap<String, Clip>,
    lengths: Option<ClipLength>,
    voices: Vec<LineVoice>,
}

impl std::fmt::Debug for VoiceClips {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceClips")
            .field("wants", &self.wants)
            .field("known", &self.known)
            .field("voices", &self.voices)
            .finish_non_exhaustive()
    }
}

impl VoiceClips {
    /// Clips the audio layer answers as they load.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every clip answered at once by `lengths`, as a world without an audio layer may.
    pub fn from_lengths(lengths: ClipLength) -> Self {
        Self {
            lengths: Some(lengths),
            ..Self::default()
        }
    }

    /// What is known of a line's clip, by its tag.
    pub fn clip(&self, tag: &str) -> Clip {
        match &self.lengths {
            Some(lengths) => lengths(tag).map_or(Clip::Missing, Clip::Ready),
            None => self.known.get(tag).copied().unwrap_or(Clip::Loading),
        }
    }

    /// The tags whose clips the runtime wants loaded: those of lines it waits at or shows, and
    /// of lines it may reach from where it waits.
    pub fn wanted(&self) -> BTreeSet<&str> {
        self.wants.iter().flatten().map(String::as_str).collect()
    }

    /// The audio layer's answer for a tag.
    pub fn answer(&mut self, tag: &str, clip: Clip) {
        if self.known.get(tag) != Some(&clip) {
            self.known.insert(tag.to_owned(), clip);
        }
    }

    /// Drops the answer for a tag, whose clip is loading again if wanted again.
    pub fn forget(&mut self, tag: &str) {
        self.known.remove(tag);
    }

    /// The clips started, stopped, paused, and resumed since the last call, oldest first.
    pub fn take_voices(&mut self) -> Vec<LineVoice> {
        std::mem::take(&mut self.voices)
    }

    pub(super) fn set_wants(&mut self, who: Wanter, tags: Vec<String>) {
        self.wants[who as usize] = tags;
    }
}

/// What is known of the clip of a line with `tag`: none without a tag or without the
/// resource.
pub(super) fn clip_of(world: &World, tag: Option<&str>) -> Clip {
    match (tag, world.try_resource::<VoiceClips>()) {
        (Some(tag), Some(clips)) => clips.clip(tag),
        _ => Clip::Missing,
    }
}

/// How a line starts: with its clip's length, without a clip, or not yet, while its clip
/// loads and it has waited less than [`CLIP_WAIT`].
pub(super) fn line_start(
    world: &World,
    tag: Option<&str>,
    waited: Duration,
) -> Option<Option<Duration>> {
    match clip_of(world, tag) {
        Clip::Ready(length) => Some(Some(length)),
        Clip::Loading if waited < CLIP_WAIT => None,
        Clip::Loading | Clip::Missing => Some(None),
    }
}

/// Sends a clip's cue to the audio layer.
pub(super) fn send(world: &World, voice: LineVoice) {
    if let Some(mut clips) = world.try_resource_mut::<VoiceClips>()
        && clips.voices.len() < QUEUED_VOICES
    {
        clips.voices.push(voice);
    }
}

/// Sets the tags a runtime wants loaded.
pub(super) fn want(world: &World, who: Wanter, tags: Vec<String>) {
    if let Some(mut clips) = world.try_resource_mut::<VoiceClips>() {
        clips.set_wants(who, tags);
    }
}
