//! Clips and clip sets (ENG-ANIM, Skeletons and clips; Animation logic).

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_render::Socket;

/// The rate cooked clips are resampled to, in samples per second.
pub const SAMPLE_RATE: f32 = 30.0;

/// The length of the clip placeholder, in seconds (ENG-ANIM, Streaming, hot reload, and
/// failures).
pub const CLIP_PLACEHOLDER_LENGTH: f32 = 1.0;

/// The crossfade of a cue whose request and clip set give none, in seconds.
pub const DEFAULT_CROSSFADE: f32 = 0.2;

/// One bone's samples in a clip, spaced evenly over the clip's length; a constant channel
/// holds one sample.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// The bone it animates, matched by name.
    pub bone: String,
    /// The bone's rotation relative to its parent.
    pub rotations: Vec<Quat>,
    /// The bone's translation relative to its parent, empty if the clip doesn't move it.
    /// Only the root bone's is played; other bones keep the target skeleton's bone lengths.
    pub translations: Vec<Vec3>,
}

/// An animation clip, as cooked.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// The clip's file and sub-asset, which errors name.
    pub name: Arc<str>,
    /// The clip's length in seconds.
    pub length: f32,
    /// A track per bone it animates.
    pub tracks: Vec<Track>,
}

impl Clip {
    /// The clip placeholder: 1 s of the bind pose.
    pub fn placeholder(name: &str) -> Self {
        Self {
            name: name.into(),
            length: CLIP_PLACEHOLDER_LENGTH,
            tracks: Vec::new(),
        }
    }

    /// The length playback times use: at least one sample interval, so a single-pose clip
    /// still has passes.
    pub(crate) fn play_length(&self) -> f32 {
        self.length.max(1.0 / SAMPLE_RATE)
    }

    /// The pair of samples around `time` and the fraction between them, for a channel of
    /// `count` samples.
    fn frame(&self, count: usize, time: f32) -> (usize, usize, f32) {
        if count < 2 || self.length <= 0.0 {
            return (0, 0, 0.0);
        }
        let f = (time / self.length).clamp(0.0, 1.0) * (count - 1) as f32;
        let i = (f.floor() as usize).min(count - 2);
        (i, i + 1, (f - i as f32).clamp(0.0, 1.0))
    }

    /// A rotation channel sampled at `time`.
    pub(crate) fn rotation(&self, samples: &[Quat], time: f32) -> Option<Quat> {
        let (a, b, t) = self.frame(samples.len(), time);
        let (qa, qb) = (*samples.get(a)?, *samples.get(b)?);
        Some(mudwright_render::slerp_shortest(qa, qb, t))
    }

    /// A translation channel sampled at `time`.
    pub(crate) fn translation(&self, samples: &[Vec3], time: f32) -> Option<Vec3> {
        let (a, b, t) = self.frame(samples.len(), time);
        Some(samples.get(a)?.lerp(*samples.get(b)?, t))
    }
}

/// A named moment in a cue (ENG-ANIM, Clip events).
#[derive(Clone, Debug, PartialEq)]
pub struct ClipEvent {
    /// The event's name, such as `foot_left`.
    pub name: Arc<str>,
    /// Seconds into the clip.
    pub time: f32,
}

/// The clip that plays a cue, with its settings.
#[derive(Clone, Debug, PartialEq)]
pub struct CueClip {
    /// The clip, or the placeholder if it failed to load.
    pub clip: Arc<Clip>,
    /// Whether it loops; one that doesn't holds its last frame when it ends.
    pub looping: bool,
    /// Whether it moves the character (ENG-ANIM, Root motion).
    pub root_motion: bool,
    /// The speed a locomotion clip was authored at, in m/s.
    pub speed: Option<f32>,
    /// How fast a root-motion clip may turn the character, in degrees per second.
    pub steer_rate: f32,
    /// The crossfade into this cue when a request gives none, in seconds.
    pub crossfade: Option<f32>,
    /// The clip events, by time.
    pub events: Vec<ClipEvent>,
}

impl CueClip {
    /// A looping clip with no events and default settings.
    pub fn looping(clip: Arc<Clip>) -> Self {
        Self {
            clip,
            looping: true,
            root_motion: false,
            speed: None,
            steer_rate: 0.0,
            crossfade: None,
            events: Vec::new(),
        }
    }

    /// A clip that plays once and holds its last frame.
    pub fn once(clip: Arc<Clip>) -> Self {
        Self {
            looping: false,
            ..Self::looping(clip)
        }
    }
}

/// A layer of an animator (ENG-ANIM, Animation logic).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// The whole body.
    Base,
    /// The bones of its mask, over the base layer, such as an attack while the legs run.
    UpperBody,
    /// Small reactions added over the layers below, such as flinches: each bone turns by its
    /// clip's rotation relative to the clip's first sample.
    Additive,
}

impl Layer {
    /// The layers, bottom first.
    pub const ALL: [Self; 3] = [Self::Base, Self::UpperBody, Self::Additive];

    /// The layer's index in [`Layer::ALL`].
    pub fn index(self) -> usize {
        match self {
            Self::Base => 0,
            Self::UpperBody => 1,
            Self::Additive => 2,
        }
    }
}

/// The bones look-at turns (ENG-ANIM, Procedural adjustments): each with its share of the
/// chain's turn, lowest first. The last bone faces the target, such as the head; the shares
/// of it and of its ancestors in the list are scaled to sum to 1. Every bone turns by its
/// share and those of its ancestors in the list, so two eyes listed after the head both turn.
#[derive(Clone, Debug, PartialEq)]
pub struct LookAtBones {
    /// Each bone's name and share.
    pub chain: Vec<(String, f32)>,
}

/// The bones foot placement uses (ENG-ANIM, Procedural adjustments): the pelvis it lowers,
/// and the feet it places. Each foot's parent and that bone's parent are the lower and upper
/// bones of its leg, which two-bone IK bends.
#[derive(Clone, Debug, PartialEq)]
pub struct FootBones {
    /// The pelvis.
    pub pelvis: String,
    /// The feet.
    pub feet: Vec<String>,
}

/// A clip set: the clips that play an animator's cues on one skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSet {
    /// The entry's name, which warnings and errors name.
    pub name: Arc<str>,
    /// The mesh whose skeleton the clips are for.
    pub mesh: Arc<str>,
    /// The clip of each cue.
    pub cues: BTreeMap<Arc<str>, CueClip>,
    /// The bone mask of a layer above the base: the named bones and their descendants. A layer
    /// without one covers every bone.
    pub masks: BTreeMap<Layer, Vec<String>>,
    /// The bones look-at turns; without them, it doesn't run.
    pub look_at: Option<LookAtBones>,
    /// The bones foot placement uses; without them, it doesn't run.
    pub feet: Option<FootBones>,
    /// Sockets it adds to the skeleton, or overrides by name (ENG-ANIM, Worn items).
    pub sockets: Vec<Socket>,
    /// Its clip events bound to visual effects.
    pub effects: Vec<EffectBinding>,
    /// Its clip events bound to sound events.
    pub sounds: Vec<SoundBinding>,
}

/// A clip event bound to a visual effect (ENG-ANIM, Clip events).
#[derive(Clone, Debug, PartialEq)]
pub struct EffectBinding {
    /// The clip event's name.
    pub event: Arc<str>,
    /// The visual effect entry.
    pub effect: Arc<str>,
    /// The socket it plays at; without one, at the entity.
    pub socket: Option<Arc<str>>,
}

/// A clip event bound to a sound event (ENG-AUD, Sounds from animation, surfaces, and
/// effects).
#[derive(Clone, Debug, PartialEq)]
pub struct SoundBinding {
    /// The clip event's name.
    pub event: Arc<str>,
    /// The sound event entry.
    pub sound: Arc<str>,
    /// The socket it plays at, which its voice follows; without one, at the entity.
    pub socket: Option<Arc<str>>,
}

impl ClipSet {
    /// An empty clip set for the skeleton of `mesh`.
    pub fn new(name: &str, mesh: &str) -> Self {
        Self {
            name: name.into(),
            mesh: mesh.into(),
            cues: BTreeMap::new(),
            masks: BTreeMap::new(),
            look_at: None,
            feet: None,
            sockets: Vec::new(),
            effects: Vec::new(),
            sounds: Vec::new(),
        }
    }

    /// Adds a socket, or overrides the skeleton's socket of its name.
    pub fn with_socket(mut self, socket: Socket) -> Self {
        self.sockets.retain(|s| s.name != socket.name);
        self.sockets.push(socket);
        self
    }

    /// Binds a clip event to a visual effect, at a socket or the entity's origin.
    pub fn with_effect(mut self, event: &str, effect: &str, socket: Option<&str>) -> Self {
        self.effects.push(EffectBinding {
            event: event.into(),
            effect: effect.into(),
            socket: socket.map(Arc::from),
        });
        self
    }

    /// Binds a clip event to a sound event, at a socket or the entity's origin.
    pub fn with_sound(mut self, event: &str, sound: &str, socket: Option<&str>) -> Self {
        self.sounds.push(SoundBinding {
            event: event.into(),
            sound: sound.into(),
            socket: socket.map(Arc::from),
        });
        self
    }

    /// Adds the clip of a cue.
    pub fn with(mut self, cue: &str, clip: CueClip) -> Self {
        self.cues.insert(cue.into(), clip);
        self
    }

    /// Adds a layer's bone mask.
    pub fn with_mask(mut self, layer: Layer, bones: &[&str]) -> Self {
        self.masks
            .insert(layer, bones.iter().map(|&b| b.to_owned()).collect());
        self
    }

    /// Names the bones look-at turns, each with its share of the turn.
    pub fn with_look_at(mut self, chain: &[(&str, f32)]) -> Self {
        let chain = chain.iter().map(|&(b, s)| (b.to_owned(), s)).collect();
        self.look_at = Some(LookAtBones { chain });
        self
    }

    /// Names the pelvis and the feet foot placement uses.
    pub fn with_feet(mut self, pelvis: &str, feet: &[&str]) -> Self {
        self.feet = Some(FootBones {
            pelvis: pelvis.to_owned(),
            feet: feet.iter().map(|&f| f.to_owned()).collect(),
        });
        self
    }

    /// The clip of a cue.
    pub fn cue(&self, cue: &str) -> Option<&CueClip> {
        self.cues.get(cue)
    }
}
