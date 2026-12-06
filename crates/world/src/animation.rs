//! Animation (ENG-ANIM): clips and clip sets, their binding to skeletons by bone name, the
//! animator's playback of requested cues on its layers, and pose evaluation.
//!
//! Playback (`Animator::playback`) is part of the deterministic simulation: it advances by the
//! tick length and nothing else (ENG-ANIM, Poses and the tick update). Pose evaluation
//! (`Animator::pose`) is visual and reads a clip set bound to the animator's skeleton. The
//! tick systems ([`register_animation`]) run locomotion and playback before physics, with
//! root motion moving the character through its controller, and evaluate poses after it, at
//! a rate that falls with distance from the camera ([`UpdateRate`]), with foot placement and
//! look-at ([`LookAt`]) applied to those evaluated every tick; render-extract hands the tick
//! poses to render. Equipped items sit at their carriers' sockets, stowed or wielded
//! ([`Wielded`]), from the tick pose ([`WORN`]). A routine NPC at its marker does its
//! period's [`Activity`] ([`Doing`]), which its routine walk updates, with its props at its
//! sockets ([`ActivityProps`]) while it holds them. Visual effects
//! ([`VisualEffect`]) play as instances of [`VisualEffects`], simulated once per frame in
//! render-extract ([`register_visual_effects`]). Clip sets are content ([`ClipSetDef`]), which
//! the cooker checks against the cues characters need of them ([`check_clip_sets`]) and against
//! cooked skeletons ([`check_skeletons`]); clips are assets, cooked from glTF animations
//! ([`clip_kind`]). An entity whose entry names a clip set gets its animator from content, and
//! [`ClipLoads`] gives the animation resource the sets animators play once their clips have
//! loaded, again after hot reload.

mod activity;
mod adjust;
mod bind;
mod clip;
mod clip_asset;
mod clip_def;
mod clip_loads;
mod playback;
mod pose;
mod procedural;
mod props;
mod rate;
mod skeleton_check;
mod systems;
mod vfx;
mod vfx_def;
mod worn;

pub use activity::{
    ACTIVITY_REACH, ALIGN_ANGLE, ALIGN_DISTANCE, ALIGN_TIMEOUT, ALIGN_TURN_RATE, Activity,
    ActivityPhase, Doing, Prop, VARIATION_INTERVAL, activity_schema, check_activity, end_activity,
};
pub(crate) use activity::{Update as ActivityUpdate, Wanted, update as update_activity};
pub use adjust::{FOOT_FADE, FOOT_REACH, LOOK_EASE, LOOK_LIMITS, LOOK_SPEED};
pub use bind::{BindError, Bound, root_scale};
pub use clip::{
    CLIP_PLACEHOLDER_LENGTH, Clip, ClipEvent, ClipSet, CueClip, DEFAULT_CROSSFADE, EffectBinding,
    FootBones, Layer, LookAtBones, SAMPLE_RATE, SoundBinding, Track,
};
pub use clip_asset::{CLIP_KIND, clip_kind, loaded_clip};
pub use clip_def::{
    CLIP_SET_FIELD, CLIP_SET_KIND, ClipSetDef, CueDef, LOCOMOTION_CUES, check_clip_set,
    check_clip_sets, clip_set_kind, clip_set_warnings,
};
pub use clip_loads::ClipLoads;
pub use playback::{Animator, MAX_CUES, MissingCues, PlaybackEvent, PlayingCue, Priority, Request};
pub use procedural::{CONVERSATION_LOOK_AT, LookAt, LookTarget};
pub use props::{ActivityProps, HeldProp, PROPS};
#[cfg(test)]
pub(crate) use rate::rate_of;
pub use rate::{HALF_RATE_DISTANCE, NEAR_DISTANCE, UpdateRate};
pub use skeleton_check::check_skeletons;
pub(crate) use systems::register_animation_components;
pub use systems::{
    ANIMATOR, AnimatedSkeleton, Animation, ClipEventSent, CueFinished, LOCOMOTION, PLAYBACK, POSE,
    RATE_SCALING, START_SPEED, TickPose, WORN, register_animation,
};
pub(crate) use vfx::start_entity_effects;
pub use vfx::{
    EffectId, EffectPlace, EntityEffects, FRAME_PARTICLES, INSTANCE_PARTICLES, MAX_STEP,
    SPAWN_HALF_DISTANCE, VISUAL_EFFECTS, VisualEffects, register_visual_effects,
};
pub use vfx_def::{
    DEFAULT_DRAW_DISTANCE, EFFECTS_FIELD, Emitter, EntityEffect, Trail, VISUAL_EFFECT_KIND,
    VisualEffect, check_visual_effect, effects_field, entity_effects, visual_effect_kind,
};
pub use worn::{Attached, OnCarrier, SlotSockets, Wielded};
pub(crate) use worn::{WIELDED, socket_transform};

#[cfg(test)]
mod activity_tests;
#[cfg(test)]
mod adjust_tests;
#[cfg(test)]
mod clip_asset_tests;
#[cfg(test)]
mod clip_def_tests;
#[cfg(test)]
mod clip_load_tests;
#[cfg(test)]
mod frame_rate_tests;
#[cfg(test)]
mod props_tests;
#[cfg(test)]
mod rate_tests;
#[cfg(test)]
mod save_tests;
#[cfg(test)]
mod skeleton_check_tests;
#[cfg(test)]
mod skin_gpu_tests;
#[cfg(test)]
mod skin_tests;
#[cfg(test)]
mod sound_tests;
#[cfg(test)]
pub(crate) mod system_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod vfx_content_tests;
#[cfg(test)]
mod vfx_tests;
#[cfg(test)]
mod worn_tests;
