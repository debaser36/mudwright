//! Animation (ENG-ANIM): clips and clip sets, their binding to skeletons by bone name, the
//! animator's playback of requested cues on its layers, and pose evaluation.
//!
//! Playback (`Animator::playback`) is part of the deterministic simulation: it advances by the
//! tick length and nothing else (ENG-ANIM, Poses and the tick update). Pose evaluation
//! (`Animator::pose`) is visual and reads a clip set bound to the animator's skeleton.

mod bind;
mod clip;
mod playback;
mod pose;

pub use bind::{BindError, Bound, root_scale};
pub use clip::{
    CLIP_PLACEHOLDER_LENGTH, Clip, ClipEvent, ClipSet, CueClip, DEFAULT_CROSSFADE, Layer,
    SAMPLE_RATE, Track,
};
pub use playback::{Animator, MAX_CUES, MissingCues, PlaybackEvent, PlayingCue, Priority, Request};

#[cfg(test)]
mod tests;
