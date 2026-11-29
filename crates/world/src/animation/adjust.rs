//! The procedural adjustments (ENG-ANIM, Procedural adjustments), applied to a blended pose:
//! look-at turns the head chain toward a target, easing within its speed cap, and foot
//! placement puts each foot on the ground below it with two-bone IK, lowering the pelvis so
//! the lower foot reaches its ground.

use mudwright_core::math::{Mat4, Quat, Vec2, Vec3};
use mudwright_render::{Bone, BonePose, bone_globals};

use super::clip::ClipSet;

/// The most look-at turns the chain, in degrees per second.
pub const LOOK_SPEED: f32 = 360.0;
/// How fast look-at speeds up and slows down, in degrees per second squared: it reaches its
/// cap in 0.1 s, so a turn of 120° takes under 0.45 s.
pub const LOOK_EASE: f32 = 3600.0;
/// Look-at's limits in total across the chain, yaw and pitch, in degrees from the end bone's
/// direction in the blended pose; a target beyond them sends the head back to rest.
pub const LOOK_LIMITS: Vec2 = Vec2::new(70.0, 40.0);
/// The most foot placement moves a foot up or down, in meters.
pub const FOOT_REACH: f32 = 0.4;
/// How long foot placement takes to fade in or out, in seconds.
pub const FOOT_FADE: f32 = 0.2;

/// The adjustment bones of a clip set bound to a skeleton, by index.
#[derive(Clone, Debug, Default)]
pub(super) struct Rig {
    /// Each look-at bone, parents first: its index, its parent's, the fraction of the turn its
    /// global rotation takes, and the fraction its parent's takes. Empty without look-at.
    look: Vec<(usize, Option<usize>, f32, f32)>,
    /// The bone that faces the target, and the inverse of its bind rotation in model space.
    end: Option<(usize, Quat)>,
    /// The bones foot placement uses.
    feet: Option<Feet>,
}

/// The bones foot placement uses, by index.
#[derive(Clone, Debug)]
struct Feet {
    pelvis: usize,
    legs: Vec<Leg>,
}

/// A leg's bones, by index, and its foot's sole.
#[derive(Clone, Copy, Debug)]
struct Leg {
    /// The upper, lower, and foot bone.
    bones: [usize; 3],
    /// The foot's height in the bind pose: its sole's depth below it.
    sole: f32,
}

impl Rig {
    /// The rig of `set` on `bones`, the skeleton of `mesh`. An adjustment whose bones the
    /// skeleton lacks is off, with one warning.
    pub(super) fn new(set: &ClipSet, bones: &[Bone], mesh: &str) -> Self {
        let index = |name: &str| bones.iter().position(|b| b.name == name);
        let bind = bone_globals(bones, &[]);
        let mut rig = Self::default();
        if let Some(look) = &set.look_at {
            let found: Option<Vec<(usize, f32)>> = look
                .chain
                .iter()
                .map(|(name, share)| index(name).map(|i| (i, *share)))
                .collect();
            match found {
                Some(chain) => rig.look_chain(bones, &bind, &chain),
                None => log::warn!(
                    "clip set {} names a look-at bone that the skeleton of {mesh} lacks; \
                     look-at is off",
                    set.name
                ),
            }
        }
        if let Some(feet) = &set.feet {
            let parent = |i: usize| bones.get(i)?.parent.map(usize::from);
            let leg = |foot: usize| {
                let lower = parent(foot)?;
                Some([parent(lower)?, lower, foot])
            };
            let legs: Option<Vec<Leg>> = feet
                .feet
                .iter()
                .map(|f| {
                    let bones = leg(index(f)?)?;
                    let sole = bind.get(bones[2])?.w_axis.y;
                    Some(Leg { bones, sole })
                })
                .collect();
            match (index(&feet.pelvis), legs) {
                (Some(pelvis), Some(legs)) => rig.feet = Some(Feet { pelvis, legs }),
                _ => log::warn!(
                    "clip set {} names a foot placement bone that the skeleton of {mesh} \
                     lacks, or a foot without two bones above it; foot placement is off",
                    set.name
                ),
            }
        }
        rig
    }

    /// Sets the look-at chain: each bone's fraction of the turn is its share and those of its
    /// ancestors in the chain, scaled so the last bone's is 1.
    fn look_chain(&mut self, bones: &[Bone], bind: &[Mat4], chain: &[(usize, f32)]) {
        let Some(&(end, _)) = chain.last() else {
            return;
        };
        let mut fraction: Vec<Option<f32>> = vec![None; bones.len()];
        let mut inherited = vec![0.0; bones.len()];
        for (i, bone) in bones.iter().enumerate() {
            let above = bone
                .parent
                .and_then(|p| inherited.get(usize::from(p)).copied())
                .unwrap_or(0.0);
            let own: f32 = chain
                .iter()
                .filter(|(b, _)| *b == i)
                .map(|(_, s)| s.max(0.0))
                .sum();
            if chain.iter().any(|(b, _)| *b == i) {
                fraction[i] = Some(above + own);
            }
            inherited[i] = above + own;
        }
        let total = inherited.get(end).copied().unwrap_or(0.0);
        if total <= 0.0 {
            return;
        }
        let parent = |i: usize| bones.get(i).and_then(|b| b.parent).map(usize::from);
        let parent_fraction = |i: usize| {
            parent(i)
                .and_then(|p| inherited.get(p).copied())
                .unwrap_or(0.0)
        };
        self.look = fraction
            .iter()
            .enumerate()
            .filter_map(|(i, f)| Some((i, parent(i), (*f)? / total, parent_fraction(i) / total)))
            .collect();
        let rest = bind.get(end).map_or(Quat::IDENTITY, rotation).inverse();
        self.end = Some((end, rest));
    }

    /// Whether the rig has an adjustment.
    pub(super) fn adjusts(&self) -> bool {
        self.end.is_some() || self.feet.is_some()
    }

    /// Whether it has look-at bones.
    pub(super) fn looks(&self) -> bool {
        self.end.is_some()
    }

    /// The look-at end bone's position in model space, for a target that looks at this
    /// skeleton's head.
    pub(super) fn eye(&self, globals: &[Mat4]) -> Option<Vec3> {
        let (end, _) = self.end?;
        globals.get(end).map(position)
    }
}

/// A bone's position from its model-space matrix.
fn position(m: &Mat4) -> Vec3 {
    m.w_axis.truncate()
}

/// A bone's rotation from its model-space matrix.
fn rotation(m: &Mat4) -> Quat {
    m.to_scale_rotation_translation().1.normalize()
}

/// A direction's yaw, positive to the left of −Z, and pitch, positive up, in radians.
fn angles(d: Vec3) -> Vec2 {
    Vec2::new(
        f32::atan2(-d.x, -d.z),
        f32::atan2(d.y, Vec2::new(d.x, d.z).length()),
    )
}

/// The rotation that turns −Z to the direction of yaw and pitch `a`, in radians.
fn facing(a: Vec2) -> Quat {
    Quat::from_rotation_y(a.x) * Quat::from_rotation_x(a.y)
}

/// Look-at's eased turn: the chain's yaw and pitch from rest, in degrees, and their speed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Look {
    pub(super) turn: Vec2,
    speed: Vec2,
}

impl Look {
    /// One tick of `dt` seconds toward `wanted`: speeding up and slowing down at the ease
    /// rate, never faster than the cap, and stopping at `wanted`.
    pub(super) fn step(&mut self, wanted: Vec2, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let error = wanted - self.turn;
        let distance = error.length();
        if distance <= 1.0e-4 {
            self.turn = wanted;
            self.speed = Vec2::ZERO;
            return;
        }
        let direction = error / distance;
        let stopping = (2.0 * LOOK_EASE * distance).sqrt();
        let want = direction * LOOK_SPEED.min(stopping).min(distance / dt);
        // Slowing down may take up to twice the ease rate: the stopping speed is sampled at
        // ticks, and lags the curve it follows.
        let slowing = want.length() < self.speed.length();
        let limit = LOOK_EASE * dt * if slowing { 2.0 } else { 1.0 };
        let speed =
            (self.speed + (want - self.speed).clamp_length_max(limit)).clamp_length_max(LOOK_SPEED);
        let step = speed * dt;
        if step.dot(direction) >= distance {
            self.turn = wanted;
            self.speed = Vec2::ZERO;
        } else {
            self.turn += step;
            self.speed = speed;
        }
    }
}

/// The turn, yaw and pitch in degrees, that points the look-at end bone of `pose` at
/// `target`, in model space; zero, the rest, for a target beyond the limits.
pub(super) fn aim(rig: &Rig, globals: &[Mat4], target: Vec3) -> Vec2 {
    let Some((end, rest)) = rig.end else {
        return Vec2::ZERO;
    };
    let Some(m) = globals.get(end) else {
        return Vec2::ZERO;
    };
    let to = target - position(m);
    if to.length_squared() < 1.0e-6 {
        return Vec2::ZERO;
    }
    let ahead = angles(rotation(m) * rest * Vec3::NEG_Z);
    let wanted = angles(to);
    let turn = Vec2::new(
        super::bind::wrap_angle(wanted.x - ahead.x),
        wanted.y - ahead.y,
    ) * 180.0
        / std::f32::consts::PI;
    if turn.x.abs() > LOOK_LIMITS.x || turn.y.abs() > LOOK_LIMITS.y {
        Vec2::ZERO
    } else {
        turn
    }
}

/// Turns the look-at chain of `pose` by `turn`, yaw and pitch in degrees from the end bone's
/// direction in the pose: each bone's global rotation takes its fraction of it.
pub(super) fn turn_chain(rig: &Rig, globals: &[Mat4], pose: &mut [BonePose], turn: Vec2) {
    let Some((end, rest)) = rig.end else {
        return;
    };
    if turn == Vec2::ZERO {
        return;
    }
    let Some(m) = globals.get(end) else {
        return;
    };
    let ahead = angles(rotation(m) * rest * Vec3::NEG_Z);
    let from = facing(ahead).inverse();
    let turn = turn.map(f32::to_radians);
    let part = |f: f32| facing(ahead + turn * f) * from;
    for &(bone, parent, own, above) in &rig.look {
        let p = parent
            .and_then(|p| globals.get(p))
            .map_or(Quat::IDENTITY, rotation);
        if let Some(local) = pose.get_mut(bone) {
            local.rotation =
                (p.inverse() * part(above).inverse() * part(own) * p * local.rotation).normalize();
        }
    }
}

/// What foot placement found below a foot, in model space: the ground's point and normal.
pub(super) type Ground = (Vec3, Vec3);

/// Places the feet of `pose` on the ground `probe` finds below each foot's model-space
/// position, by `weight`: lowers the pelvis so the lowest foot reaches its ground, bends each
/// leg so its foot rests on it, and tilts the foot with the surface. A foot over no ground
/// keeps its pose.
pub(super) fn place_feet(
    rig: &Rig,
    bones: &[Bone],
    pose: &mut [BonePose],
    weight: f32,
    mut probe: impl FnMut(Vec3) -> Option<Ground>,
) {
    let Some(Feet { pelvis, legs }) = &rig.feet else {
        return;
    };
    if weight <= 0.0 {
        return;
    }
    let globals = bone_globals(bones, pose);
    let mut targets = Vec::with_capacity(legs.len());
    let mut drop = 0.0f32;
    for &Leg { bones: leg, sole } in legs {
        let Some(foot) = globals.get(leg[2]).map(position) else {
            targets.push(None);
            continue;
        };
        let target = probe(foot).map(|(point, normal)| {
            let normal = normal.normalize_or(Vec3::Y);
            // The sole rests on the ground, and a lifted foot keeps its height above it.
            let wanted = point + normal * sole + Vec3::Y * (foot.y - sole);
            let mut offset = (wanted - foot) * weight;
            offset.y = offset.y.clamp(-FOOT_REACH, FOOT_REACH);
            let tilt = Quat::IDENTITY.slerp(Quat::from_rotation_arc(Vec3::Y, normal), weight);
            (foot + offset, tilt)
        });
        if let Some((at, _)) = target {
            drop = drop.min(at.y - foot.y);
        }
        targets.push(target);
    }
    if drop < 0.0 {
        let parent = bones
            .get(*pelvis)
            .and_then(|b| b.parent)
            .and_then(|p| globals.get(usize::from(p)))
            .map_or(Quat::IDENTITY, rotation);
        if let Some(p) = pose.get_mut(*pelvis) {
            p.translation += parent.inverse() * Vec3::new(0.0, drop, 0.0);
        }
    }
    let globals = bone_globals(bones, pose);
    for (leg, target) in legs.iter().zip(targets) {
        if let Some((at, tilt)) = target {
            bend(bones, &globals, pose, leg.bones, at, tilt);
        }
    }
}

/// Two-bone IK: bends the leg `[upper, lower, foot]` so the foot reaches `target`, keeping
/// the plane its knee bends in, or bending it forward from a straight leg, and turns the foot
/// by `tilt` from its pose's rotation in model space.
fn bend(
    bones: &[Bone],
    globals: &[Mat4],
    pose: &mut [BonePose],
    [upper, lower, foot]: [usize; 3],
    target: Vec3,
    tilt: Quat,
) {
    let (Some(ma), Some(mb), Some(mc)) =
        (globals.get(upper), globals.get(lower), globals.get(foot))
    else {
        return;
    };
    let (a, b, c) = (position(ma), position(mb), position(mc));
    let (ra, rb, rc) = (rotation(ma), rotation(mb), rotation(mc));
    let parent = bones
        .get(upper)
        .and_then(|bone| bone.parent)
        .and_then(|p| globals.get(usize::from(p)))
        .map_or(Quat::IDENTITY, rotation);
    let (thigh, shin) = ((b - a).length(), (c - b).length());
    let to = target - a;
    let (Some(along), Some(knee_dir)) = (to.try_normalize(), (b - a).try_normalize()) else {
        return;
    };
    if thigh < 1.0e-4 || shin < 1.0e-4 {
        return;
    }
    let reach = to
        .length()
        .clamp((thigh - shin).abs() + 1.0e-4, thigh + shin - 1.0e-4);
    let off_line = |v: Vec3| (v - along * v.dot(along)).try_normalize();
    let Some(pole) = off_line(b - a).or_else(|| off_line(Vec3::NEG_Z)) else {
        return;
    };
    let cos =
        ((thigh * thigh + reach * reach - shin * shin) / (2.0 * thigh * reach)).clamp(-1.0, 1.0);
    let sin = (1.0 - cos * cos).max(0.0).sqrt();
    let knee = a + (along * cos + pole * sin) * thigh;
    let reached = a + along * reach;
    let (Some(knee_to), Some(shin_from), Some(shin_to)) = (
        (knee - a).try_normalize(),
        (c - b).try_normalize(),
        (reached - knee).try_normalize(),
    ) else {
        return;
    };
    let hip = Quat::from_rotation_arc(knee_dir, knee_to);
    let shin_turn = Quat::from_rotation_arc((hip * shin_from).normalize(), shin_to);
    let ra2 = (hip * ra).normalize();
    let rb2 = (shin_turn * hip * rb).normalize();
    let rc2 = (tilt * rc).normalize();
    if let Some(p) = pose.get_mut(upper) {
        p.rotation = (parent.inverse() * ra2).normalize();
    }
    if let Some(p) = pose.get_mut(lower) {
        p.rotation = (ra2.inverse() * rb2).normalize();
    }
    if let Some(p) = pose.get_mut(foot) {
        p.rotation = (rb2.inverse() * rc2).normalize();
    }
}
