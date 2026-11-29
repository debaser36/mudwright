//! A clip set bound to one skeleton by bone name (ENG-ANIM, Skeletons and clips).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use mudwright_render::{Bone, BonePose, Skeleton, bone_globals};

use super::clip::{Clip, ClipSet, Layer};

/// Heights at or below this are at the ground, in meters.
const GROUND: f32 = 0.01;

/// A clip set that doesn't fit a skeleton: the animator holds the bind pose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindError {
    /// The clip set.
    pub clip_set: Arc<str>,
    /// The mesh whose skeleton it was bound to.
    pub mesh: Arc<str>,
    /// What doesn't fit.
    pub reason: String,
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "clip set {} doesn't fit the skeleton of {}: {}; it holds the bind pose",
            self.clip_set, self.mesh, self.reason
        )
    }
}

impl std::error::Error for BindError {}

/// The scale of a clip's root translation on `target`, for a clip authored on `reference`:
/// the ratio of their root bones' heights in the bind pose, or of the skeletons' heights,
/// their highest bones, if either root is at the ground.
pub fn root_scale(reference: &[Bone], target: &[Bone]) -> f32 {
    let heights = |bones: &[Bone]| {
        let globals = bone_globals(bones, &[]);
        let root = globals.first().map_or(0.0, |m| m.w_axis.y);
        let top = globals.iter().map(|m| m.w_axis.y).fold(0.0, f32::max);
        (root, top)
    };
    let ((root_a, top_a), (root_b, top_b)) = (heights(reference), heights(target));
    if root_a > GROUND && root_b > GROUND {
        root_b / root_a
    } else if top_a > GROUND && top_b > GROUND {
        top_b / top_a
    } else {
        1.0
    }
}

/// A cue's clip bound to the skeleton.
#[derive(Clone, Debug)]
struct BoundClip {
    clip: Arc<Clip>,
    /// The bone index and track index of each track the skeleton has the bone of.
    tracks: Vec<(usize, usize)>,
}

/// A clip set bound to a skeleton: its clips' tracks matched to the bones by name, and its
/// bone masks as one flag per bone.
#[derive(Clone, Debug)]
pub struct Bound {
    bones: Arc<[Bone]>,
    bind: Vec<BonePose>,
    /// The bone the reference skeleton's root bone matches, whose translation clips play.
    root: usize,
    root_scale: f32,
    cues: BTreeMap<Arc<str>, BoundClip>,
    masks: [Option<Vec<bool>>; 3],
}

impl Bound {
    /// Binds `set`, whose clips were authored on `reference`, to `target`. Tracks of bones
    /// the target lacks are skipped; a clip that shares no bones with it, or a target without
    /// the reference's root bone, fails the check.
    pub fn new(set: &ClipSet, reference: &Skeleton, target: &Skeleton) -> Result<Self, BindError> {
        let fail = |reason: String| BindError {
            clip_set: Arc::clone(&set.name),
            mesh: Arc::clone(&target.mesh),
            reason,
        };
        let index = |name: &str| target.bones.iter().position(|b| b.name == name);
        let root = match reference.bones.first() {
            Some(root) => index(&root.name)
                .ok_or_else(|| fail(format!("it lacks the root bone {:?}", root.name)))?,
            None => 0,
        };
        let mut cues = BTreeMap::new();
        for (cue, settings) in &set.cues {
            let clip = &settings.clip;
            let tracks: Vec<(usize, usize)> = clip
                .tracks
                .iter()
                .enumerate()
                .filter_map(|(t, track)| index(&track.bone).map(|b| (b, t)))
                .collect();
            if tracks.is_empty() && !clip.tracks.is_empty() {
                return Err(fail(format!(
                    "clip {} of cue {cue:?} shares no bones with it",
                    clip.name
                )));
            }
            let clip = Arc::clone(clip);
            cues.insert(Arc::clone(cue), BoundClip { clip, tracks });
        }
        let mut bound = Self::bind_pose(target);
        bound.root = root;
        bound.root_scale = root_scale(&reference.bones, &target.bones);
        bound.cues = cues;
        for (layer, names) in &set.masks {
            let mut mask: Vec<bool> = Vec::with_capacity(target.bones.len());
            for bone in target.bones.iter() {
                let parent = bone.parent.and_then(|p| mask.get(usize::from(p))).copied();
                mask.push(parent.unwrap_or(false) || names.contains(&bone.name));
            }
            if let Some(slot) = bound.masks.get_mut(layer.index()) {
                *slot = Some(mask);
            }
        }
        Ok(bound)
    }

    /// A skeleton with no clips, which holds its bind pose.
    pub fn bind_pose(skeleton: &Skeleton) -> Self {
        Self {
            bones: Arc::clone(&skeleton.bones),
            bind: skeleton.bones.iter().map(BonePose::bind).collect(),
            root: 0,
            root_scale: 1.0,
            cues: BTreeMap::new(),
            masks: [None, None, None],
        }
    }

    /// The skeleton's bones.
    pub fn bones(&self) -> &[Bone] {
        &self.bones
    }

    /// The bind pose.
    pub fn bind(&self) -> &[BonePose] {
        &self.bind
    }

    /// Whether a layer changes a bone.
    pub(crate) fn masked(&self, layer: Layer, bone: usize) -> bool {
        match self.masks.get(layer.index()).and_then(Option::as_ref) {
            Some(mask) => mask.get(bone).copied().unwrap_or(false),
            None => true,
        }
    }

    /// Writes the pose of `cue` at `time` over `out`, which starts as the bind pose; bones the
    /// clip doesn't animate keep what `out` holds. With `first`, samples the clip's first
    /// sample instead, the reference of an additive layer. False if the set has no such cue.
    pub(crate) fn sample(&self, cue: &str, time: f32, first: bool, out: &mut [BonePose]) -> bool {
        let Some(bound) = self.cues.get(cue) else {
            return false;
        };
        let clip = &bound.clip;
        let time = if first { 0.0 } else { time };
        for &(bone, t) in &bound.tracks {
            let (Some(track), Some(pose)) = (clip.tracks.get(t), out.get_mut(bone)) else {
                continue;
            };
            if let Some(r) = clip.rotation(&track.rotations, time) {
                pose.rotation = r;
            }
            if bone == self.root
                && let Some(p) = clip.translation(&track.translations, time)
            {
                pose.translation = p * self.root_scale;
            }
        }
        true
    }
}
