//! The time each part of the physics budget takes (ENG-PHYS, Budget): the tick's physics
//! systems add theirs to the [`Physics`] resource, and whoever measures the budget takes them.

use std::time::{Duration, Instant};

use mudwright_ecs::{Context, World};

use super::Physics;

/// The time the tick's physics systems took since the last [`Physics::take_times`], by part
/// of the budget table (ENG-PHYS, Budget).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhysicsTimes {
    /// P3: the character controllers.
    pub characters: Duration,
    /// P4: the solver step, which moves loose objects and moving platforms.
    pub step: Duration,
    /// P2: path planning and NPC door use.
    pub paths: Duration,
    /// P2: the crowd update, the rest of P2.
    pub crowd: Duration,
    /// P1, P5, and P6: sync in, triggers, and sync out.
    pub sync: Duration,
}

impl PhysicsTimes {
    /// Each part's share of the 1.5 ms per tick.
    pub const BUDGET: Self = Self {
        characters: Duration::from_micros(500),
        step: Duration::from_micros(300),
        paths: Duration::from_micros(300),
        crowd: Duration::from_micros(200),
        sync: Duration::from_micros(200),
    };

    /// The parts with their names in the budget table.
    pub fn parts(&self) -> [(&'static str, Duration); 5] {
        [
            ("character controllers", self.characters),
            ("solver step", self.step),
            ("path planning and NPC door use", self.paths),
            ("crowd update", self.crowd),
            ("triggers, sync in and out", self.sync),
        ]
    }

    /// The time of all parts.
    pub fn total(&self) -> Duration {
        self.parts().iter().map(|(_, d)| *d).sum()
    }
}

impl Physics {
    /// The time each part of the budget took since the last call, which resets them.
    pub fn take_times(&mut self) -> PhysicsTimes {
        std::mem::take(&mut self.times)
    }
}

/// `system`, adding the time it takes to the part `part` picks.
pub(super) fn timed(
    part: fn(&mut PhysicsTimes) -> &mut Duration,
    mut system: impl FnMut(&mut World, &mut Context<'_>) + 'static,
) -> impl FnMut(&mut World, &mut Context<'_>) + 'static {
    move |world, cx| {
        let start = Instant::now();
        system(world, cx);
        if let Some(mut p) = world.try_resource_mut::<Physics>() {
            *part(&mut p.times) += start.elapsed();
        }
    }
}
