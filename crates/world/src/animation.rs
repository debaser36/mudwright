//! Animation (ENG-ANIM): clips and clip sets, their binding to skeletons by bone name, the
//! animator's playback of requested cues on its layers, and pose evaluation.
//!
//! Playback (`Animator::playback`) is part of the deterministic simulation: it advances by the
//! tick length and nothing else (ENG-ANIM, Poses and the tick update). Pose evaluation
//! (`Animator::pose`) is visual and reads a clip set bound to the animator's skeleton. The
//! tick systems ([`register_animation`]) run locomotion and playback before physics, with
//! root motion moving the character through its controller, and evaluate poses after it, at
//! a rate that falls with distance from the camera ([`UpdateRate`]); render-extract hands the
//! tick poses to render.

mod bind;
mod clip;
mod playback;
mod pose;
mod rate;
mod systems;

pub use bind::{BindError, Bound, root_scale};
pub use clip::{
    CLIP_PLACEHOLDER_LENGTH, Clip, ClipEvent, ClipSet, CueClip, DEFAULT_CROSSFADE, Layer,
    SAMPLE_RATE, Track,
};
pub use playback::{Animator, MAX_CUES, MissingCues, PlaybackEvent, PlayingCue, Priority, Request};
pub use rate::{HALF_RATE_DISTANCE, NEAR_DISTANCE, UpdateRate};
pub(crate) use systems::register_animation_components;
pub use systems::{
    AnimatedSkeleton, Animation, ClipEventSent, CueFinished, LOCOMOTION, PLAYBACK, POSE,
    RATE_SCALING, START_SPEED, TickPose, register_animation,
};

#[cfg(test)]
mod rate_tests;
#[cfg(test)]
mod system_tests;
#[cfg(test)]
mod tests;
