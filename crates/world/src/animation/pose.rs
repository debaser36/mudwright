//! Pose evaluation (ENG-ANIM, Poses and the tick update; Animation logic): each layer's cues
//! blended by weight, the layers stacked over the base through their bone masks.

use mudwright_core::math::{Quat, Vec3, Vec4};
use mudwright_render::{BonePose, slerp_shortest};

use super::bind::Bound;
use super::clip::Layer;
use super::playback::Animator;

impl Animator {
    /// The animator's pose on the skeleton `bound` binds its clip set to: the base layer's cues
    /// blended by weight, then the upper-body layer over the bones of its mask, then the
    /// additive layer.
    pub fn pose(&self, bound: &Bound) -> Vec<BonePose> {
        let mut pose = self.base_pose(bound);
        if let Some((upper, opacity)) = blend(self, Layer::UpperBody, bound) {
            for (b, (p, u)) in pose.iter_mut().zip(&upper).enumerate() {
                if bound.masked(Layer::UpperBody, b) {
                    *p = BonePose::blend(p, u, opacity);
                }
            }
        }
        let mut sample = bound.bind().to_vec();
        let mut first = bound.bind().to_vec();
        for c in self.cues(Layer::Additive) {
            if c.weight <= 0.0 {
                continue;
            }
            sample.copy_from_slice(bound.bind());
            first.copy_from_slice(bound.bind());
            if !bound.sample(&c.cue, c.time, false, &mut sample)
                || !bound.sample(&c.cue, c.time, true, &mut first)
            {
                continue;
            }
            for (b, p) in pose.iter_mut().enumerate() {
                if !bound.masked(Layer::Additive, b) {
                    continue;
                }
                let (Some(s), Some(f)) = (sample.get(b), first.get(b)) else {
                    continue;
                };
                let delta = f.rotation.inverse() * s.rotation;
                p.rotation = (p.rotation
                    * slerp_shortest(Quat::IDENTITY, delta, c.weight.min(1.0)))
                .normalize();
            }
        }
        pose
    }

    /// The base layer's pose alone, which NPCs on the reduced update show (ENG-ANIM, Update
    /// rate).
    pub fn base_pose(&self, bound: &Bound) -> Vec<BonePose> {
        match blend(self, Layer::Base, bound) {
            Some((base, _)) => base,
            None => bound.bind().to_vec(),
        }
    }
}

/// A layer's cues blended by their weights, normalized, and the layer's opacity: the sum of
/// its weights, at most 1. None if no cue on it has a weight.
fn blend(animator: &Animator, layer: Layer, bound: &Bound) -> Option<(Vec<BonePose>, f32)> {
    let cues = animator.cues(layer);
    let total: f32 = cues.iter().map(|c| c.weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let n = bound.bind().len();
    let mut rotations = vec![Vec4::ZERO; n];
    let mut translations = vec![Vec3::ZERO; n];
    let mut scales = vec![Vec3::ZERO; n];
    let mut sample = bound.bind().to_vec();
    let mut used = 0.0;
    for c in cues.iter().filter(|c| c.weight > 0.0) {
        sample.copy_from_slice(bound.bind());
        if !bound.sample(&c.cue, c.time, false, &mut sample) {
            continue;
        }
        used += c.weight;
        for (b, s) in sample.iter().enumerate() {
            let (Some(r), Some(t), Some(k)) = (
                rotations.get_mut(b),
                translations.get_mut(b),
                scales.get_mut(b),
            ) else {
                continue;
            };
            let q = Vec4::from(s.rotation);
            // Quaternions q and -q are one rotation: add each on the side of the sum so far.
            let q = if r.dot(q) < 0.0 { -q } else { q };
            *r += q * c.weight;
            *t += s.translation * c.weight;
            *k += s.scale * c.weight;
        }
    }
    if used <= 0.0 {
        return None;
    }
    let pose = bound
        .bind()
        .iter()
        .zip(rotations.iter().zip(translations.iter().zip(&scales)))
        .map(|(bind, (r, (t, k)))| {
            if r.length_squared() <= 0.0 {
                return *bind;
            }
            BonePose {
                translation: *t / used,
                rotation: Quat::from_vec4(r.normalize()),
                scale: *k / used,
            }
        })
        .collect();
    Some((pose, used.min(1.0)))
}
