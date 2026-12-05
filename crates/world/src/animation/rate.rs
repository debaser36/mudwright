//! The pose update rate (ENG-ANIM, Update rate): which animators evaluate their poses in a
//! tick, by their distance from the camera and render's report of what the last frame drew,
//! and the tick pose each sends, interpolated between its last two evaluated poses on the
//! ticks between evaluations.

use std::sync::Arc;

use mudwright_ecs::{Entity, Transform, World};
use mudwright_render::{BonePose, Scene};

use crate::extract::Extracted;
use crate::npc::{Engaged, reduced_update};
use crate::physics::Player;

/// Within this distance from the camera, in meters, a fully simulated NPC's pose is evaluated
/// every tick, in view or not. It is also the adjustment distance.
pub const NEAR_DISTANCE: f32 = 20.0;
/// Beyond the near distance and up to this one, a fully simulated NPC in view is evaluated
/// every 2nd tick; beyond it, every 4th.
pub const HALF_RATE_DISTANCE: f32 = 40.0;

/// How often an animator's pose is evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateRate {
    /// Every tick, with every layer.
    EveryTick,
    /// Every 2nd or 4th tick, staggered across ticks, with every layer.
    Every(u32),
    /// With the NPC's reduced update, the base layer only.
    Reduced,
    /// Not at all: out of view.
    Off,
}

impl UpdateRate {
    /// Orders the rates from fastest to slowest.
    fn rank(self) -> u32 {
        match self {
            Self::EveryTick => 1,
            Self::Every(n) => n.max(1),
            Self::Reduced => u32::MAX - 1,
            Self::Off => u32::MAX,
        }
    }
}

/// An animator's rate in a tick, and whether its pose is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Due {
    pub(super) rate: UpdateRate,
    pub(super) due: bool,
}

/// What the pose system knows of the view: the camera and render's report of the last frame,
/// in a world whose scene a renderer draws.
#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    pub(super) scene: &'a Scene,
    pub(super) extracted: Option<&'a Extracted>,
}

/// The first row of the Update rate table that matches the animator. Without a view, as in
/// a world that nothing draws, every animator counts as near and in view.
pub(super) fn due(world: &World, e: Entity, view: Option<View<'_>>) -> Due {
    let every_tick = Due {
        rate: UpdateRate::EveryTick,
        due: true,
    };
    if world.has::<Player>(e) || world.has::<Engaged>(e) {
        return every_tick;
    }
    let reduced = reduced_update(world, e).map(|r| Due {
        rate: UpdateRate::Reduced,
        due: r.due,
    });
    let Some(view) = view else {
        return reduced.unwrap_or(every_tick);
    };
    let distance = world
        .get::<Transform>(e)
        .map_or(0.0, |t| t.translation.distance(view.scene.camera.position));
    if reduced.is_none() && distance <= NEAR_DISTANCE {
        return every_tick;
    }
    let in_view = view
        .extracted
        .and_then(|x| x.instance(e))
        .is_some_and(|h| view.scene.was_drawn(h));
    if !in_view {
        return Due {
            rate: UpdateRate::Off,
            due: false,
        };
    }
    if let Some(r) = reduced {
        return r;
    }
    let n = if distance <= HALF_RATE_DISTANCE { 2 } else { 4 };
    Due {
        rate: UpdateRate::Every(n),
        due: (world.tick() + u64::from(e.index())).is_multiple_of(u64::from(n)),
    }
}

/// An animator's evaluated poses (transient): its rate in the last tick it sent a pose, its
/// last two evaluated poses, and the ticks between them and since the last.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PoseState {
    rate: UpdateRate,
    from: Arc<[BonePose]>,
    to: Arc<[BonePose]>,
    gap: u32,
    since: u32,
}

impl PoseState {
    /// Marks it out of view, so it sends its next pose as a teleported one.
    pub(super) fn hide(&mut self) {
        self.rate = UpdateRate::Off;
    }

    /// The pose it sends: from `from` toward `to` by one more tick in `gap`, so its tick
    /// poses move by equal steps and reach `to` in the tick before the next evaluation.
    fn sent(&self) -> Arc<[BonePose]> {
        let t = (self.since + 1) as f32 / self.gap.max(1) as f32;
        if t >= 1.0 || self.from.len() != self.to.len() {
            return Arc::clone(&self.to);
        }
        self.from
            .iter()
            .zip(self.to.iter())
            .map(|(a, b)| BonePose::blend(a, b, t))
            .collect()
    }
}

/// What an animator sends in one tick.
#[derive(Debug, PartialEq)]
pub(super) struct Sent {
    pub(super) state: PoseState,
    pub(super) pose: Arc<[BonePose]>,
    pub(super) teleported: bool,
}

/// One tick of an animator's pose schedule: `None` while it is out of view, which sends no
/// pose. An animator that comes into view, moves to a faster rate, or was teleported is
/// evaluated now and sends that pose as a teleported pose (ENG-ANIM-031).
pub(super) fn step(
    old: Option<&PoseState>,
    due: Due,
    teleported: bool,
    evaluate: impl FnOnce() -> Arc<[BonePose]>,
) -> Option<Sent> {
    if due.rate == UpdateRate::Off {
        return None;
    }
    let faster = old.is_none_or(|s| due.rate.rank() < s.rate.rank());
    let teleported = teleported || faster;
    let state = match old {
        Some(s) if !teleported && !due.due => PoseState {
            rate: due.rate,
            since: s.since + 1,
            ..s.clone()
        },
        Some(s) if !teleported => PoseState {
            rate: due.rate,
            from: Arc::clone(&s.to),
            to: evaluate(),
            gap: s.since + 1,
            since: 0,
        },
        _ => {
            let pose = evaluate();
            PoseState {
                rate: due.rate,
                from: Arc::clone(&pose),
                to: pose,
                gap: 1,
                since: 0,
            }
        }
    };
    Some(Sent {
        pose: state.sent(),
        state,
        teleported,
    })
}

/// The rate of an animator's last pose sent, for tests.
#[cfg(test)]
pub(crate) fn rate_of(world: &World, e: Entity) -> Option<UpdateRate> {
    world.get::<PoseState>(e).map(|s| s.rate)
}
