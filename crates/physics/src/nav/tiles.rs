//! The navmesh's tiles around navigation invokers (ENG-PHYS, Navmesh tiles, Tile inputs and
//! staleness, and Tile jobs and the worker pool): which tiles are wanted, their input
//! versions, their builds as worker jobs, and finished tiles added in frame step 2.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mudwright_core::math::Vec3;
use mudwright_core::{JobClass, JobHandle, WorkerPool};

use super::{NavAgent, NavError, NavTile, TILE_BORDER, TILE_SIZE, TileCoord, overlaps};
use crate::world::PhysicsWorld;

/// How far beyond its navigation radius an invoker keeps a tile, in meters.
pub const DROP_MARGIN: f32 = 10.0;

/// The most tile jobs that run at once; a pool of 4 workers or fewer runs one fewer than it
/// has workers.
pub const MAX_TILE_JOBS: usize = 4;

/// Frame step 2's time for gathering tile inputs and adding finished tiles. Each frame does
/// at least one of each.
pub const NAV_SLICE: Duration = Duration::from_micros(200);

/// A navigation invoker: the player or a fully simulated NPC (ENG-PHYS, Navmesh tiles).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Invoker {
    /// One near the player, which wants every tile within `radius` of `position`.
    Near {
        /// Where it stands.
        position: Vec3,
        /// The navigation radius, in meters.
        radius: f32,
    },
    /// One far from the player, such as an engaged NPC far away, which wants only the tile it
    /// stands in and the 8 around it.
    Far(Vec3),
}

impl Invoker {
    fn position(self) -> Vec3 {
        match self {
            Invoker::Near { position, .. } | Invoker::Far(position) => position,
        }
    }

    /// The tiles it may want, with one more on each side, so one exactly at its reach counts.
    fn reach(self) -> impl Iterator<Item = TileCoord> {
        let (p, r) = match self {
            Invoker::Near { position, radius } => (position, radius),
            Invoker::Far(position) => (position, TILE_SIZE),
        };
        let lo = TileCoord::containing(p - Vec3::new(r, 0.0, r));
        let hi = TileCoord::containing(p + Vec3::new(r, 0.0, r));
        (lo.x - 1..=hi.x + 1)
            .flat_map(move |x| (lo.z - 1..=hi.z + 1).map(move |z| TileCoord { x, z }))
    }

    fn wants(self, coord: TileCoord) -> bool {
        match self {
            Invoker::Near { position, radius } => distance(position, coord) <= radius,
            Invoker::Far(position) => {
                let at = TileCoord::containing(position);
                (coord.x - at.x).abs() <= 1 && (coord.z - at.z).abs() <= 1
            }
        }
    }

    fn keeps(self, coord: TileCoord) -> bool {
        match self {
            Invoker::Near { position, radius } => distance(position, coord) <= radius + DROP_MARGIN,
            Invoker::Far(position) => {
                let (dx, dz) = gaps(position, coord);
                dx.max(dz) <= TILE_SIZE + DROP_MARGIN
            }
        }
    }
}

/// How far `p` lies from the tile along X and along Z, seen from above.
fn gaps(p: Vec3, coord: TileCoord) -> (f32, f32) {
    let [x0, z0, x1, z1] = coord.rect(0.0);
    (
        (x0 - p.x).max(p.x - x1).max(0.0),
        (z0 - p.z).max(p.z - z1).max(0.0),
    )
}

/// How far `p` lies from the tile, seen from above.
fn distance(p: Vec3, coord: TileCoord) -> f32 {
    let (dx, dz) = gaps(p, coord);
    dx.hypot(dz)
}

/// A tile build that finished, for the log a test or a profiler reads.
#[derive(Clone, PartialEq, Debug)]
pub struct TileBuild {
    /// The tile.
    pub coord: TileCoord,
    /// The name of the thread that built it.
    pub thread: Option<String>,
    /// How long the build took.
    pub time: Duration,
    /// Whether it went into the navmesh. A build whose inputs changed since it started, whose
    /// tile is pending or no longer wanted, or that failed, is discarded.
    pub added: bool,
}

/// A wanted tile: its input version, the version in the navmesh, and the version its running
/// build sees. Versions come from one counter, so a build never matches a later tile at the
/// same place.
struct TileState {
    version: u64,
    built: Option<u64>,
    job: Option<(u64, JobHandle)>,
}

/// A build's result, waiting for frame step 2.
struct Finished {
    coord: TileCoord,
    version: u64,
    thread: Option<String>,
    time: Duration,
    tile: Result<NavTile, NavError>,
}

type Results = Arc<Mutex<Vec<Finished>>>;

/// The tiles the invokers want, kept built from the current static collision.
pub struct NavTiles {
    agent: NavAgent,
    tiles: BTreeMap<TileCoord, TileState>,
    next_version: u64,
    results: Results,
    log: Option<Vec<TileBuild>>,
}

impl NavTiles {
    /// No tiles yet, built for `agent`.
    pub fn new(agent: NavAgent) -> Self {
        NavTiles {
            agent,
            tiles: BTreeMap::new(),
            next_version: 0,
            results: Results::default(),
            log: None,
        }
    }

    /// The navigation agent the tiles are built for.
    pub fn agent(&self) -> NavAgent {
        self.agent
    }

    /// Changes the navigation agent; every tile is built again.
    pub fn set_agent(&mut self, agent: NavAgent) {
        if agent != self.agent {
            self.agent = agent;
            for t in self.tiles.values_mut() {
                self.next_version += 1;
                t.version = self.next_version;
            }
        }
    }

    /// Frame step 2's navigation work. Tiles whose inputs changed get new versions; tiles that
    /// `invokers` want are added, and those no invoker keeps are dropped from the navmesh;
    /// finished builds go into the navmesh if their version is still current and their tile
    /// isn't `pending`, and are discarded otherwise; then tiles that need a build, nearest an
    /// invoker first, are gathered and submitted to `pool`, at most [`MAX_TILE_JOBS`] at
    /// once and one fewer than the pool's workers. Builds are long jobs below every load
    /// priority, so the pool runs them, with cooks, on one fewer worker than it has
    /// (ENG-PHYS-060). Gathering and adding stop once `slice` is spent; `None` doesn't limit
    /// them.
    pub fn update<C: 'static>(
        &mut self,
        physics: &mut PhysicsWorld,
        invokers: &[Invoker],
        pending: &BTreeSet<TileCoord>,
        pool: &mut WorkerPool<C>,
        slice: Option<Duration>,
    ) {
        let start = Instant::now();
        let room = |done: usize| done == 0 || slice.is_none_or(|s| start.elapsed() < s);
        self.note_changes(physics);
        self.follow_invokers(physics, invokers, pool);
        // Finished builds.
        let finished = std::mem::take(&mut *self.lock_results());
        let mut waiting = Vec::new();
        let mut added = 0;
        for f in finished {
            let Some(state) = self
                .tiles
                .get_mut(&f.coord)
                .filter(|s| s.job.is_some_and(|(v, _)| v == f.version))
            else {
                // Its tile was dropped, or dropped and wanted again.
                log_build(&mut self.log, &f, false);
                continue;
            };
            if f.version != state.version || pending.contains(&f.coord) {
                state.job = None;
                log_build(&mut self.log, &f, false);
                continue;
            }
            if !room(added) {
                waiting.push(f);
                continue;
            }
            added += 1;
            state.job = None;
            state.built = Some(f.version);
            let coord = f.coord;
            let result = match f.tile {
                Ok(tile) => physics.insert_tile(tile),
                Err(e) => Err(e),
            };
            if let Err(e) = &result {
                // Inputs that fail once fail again: the tile waits for a change.
                log::warn!(
                    "the navmesh tile ({}, {}) wasn't built: {e}",
                    coord.x,
                    coord.z
                );
            }
            let ok = result.is_ok();
            if let Some(log) = &mut self.log {
                log.push(TileBuild {
                    coord,
                    thread: f.thread,
                    time: f.time,
                    added: ok,
                });
            }
        }
        if !waiting.is_empty() {
            let mut results = self.lock_results();
            waiting.append(&mut results);
            *results = waiting;
        }
        // New builds, nearest first.
        let limit = MAX_TILE_JOBS.min(pool.workers().saturating_sub(1)).max(1);
        let mut running = self.building();
        let mut queue: Vec<(f32, TileCoord)> = self
            .tiles
            .iter()
            .filter(|(c, t)| t.job.is_none() && t.built != Some(t.version) && !pending.contains(c))
            .map(|(&c, _)| {
                let d = invokers
                    .iter()
                    .map(|i| distance(i.position(), c))
                    .fold(f32::MAX, f32::min);
                (d, c)
            })
            .collect();
        queue.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut gathered = 0;
        for (_, coord) in queue {
            if running >= limit || !room(gathered) {
                break;
            }
            let Some(state) = self.tiles.get_mut(&coord) else {
                continue;
            };
            let input = physics.tile_input(coord, self.agent);
            let version = state.version;
            let results = Arc::clone(&self.results);
            let job = pool.submit_long(
                JobClass::Lowest,
                move || {
                    let start = Instant::now();
                    let tile = input.build();
                    Finished {
                        coord,
                        version,
                        thread: std::thread::current().name().map(str::to_owned),
                        time: start.elapsed(),
                        tile,
                    }
                },
                move |f, _: &mut C| {
                    results
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(f);
                },
            );
            state.job = Some((version, job));
            running += 1;
            gathered += 1;
        }
    }

    /// Gives every wanted tile under a changed rectangle a new version.
    fn note_changes(&mut self, physics: &mut PhysicsWorld) {
        for rect in physics.take_nav_changes() {
            for (coord, t) in &mut self.tiles {
                if overlaps(coord.rect(TILE_BORDER), rect) {
                    self.next_version += 1;
                    t.version = self.next_version;
                }
            }
        }
    }

    /// Adds the tiles `invokers` want, and drops those none of them keeps, cancelling their
    /// builds.
    fn follow_invokers<C>(
        &mut self,
        physics: &mut PhysicsWorld,
        invokers: &[Invoker],
        pool: &mut WorkerPool<C>,
    ) {
        let wanted: BTreeSet<TileCoord> = invokers
            .iter()
            .flat_map(|&i| i.reach().filter(move |&c| i.wants(c)))
            .collect();
        self.tiles.retain(|&c, t| {
            let kept = wanted.contains(&c) || invokers.iter().any(|i| i.keeps(c));
            if !kept {
                if let Some((_, job)) = t.job {
                    // A build already running finishes, and its result is discarded.
                    pool.cancel(job);
                }
                if t.built.is_some() {
                    physics.remove_tile(c);
                }
            }
            kept
        });
        for c in wanted {
            if !self.tiles.contains_key(&c) {
                self.next_version += 1;
                self.tiles.insert(
                    c,
                    TileState {
                        version: self.next_version,
                        built: None,
                        job: None,
                    },
                );
            }
        }
    }

    fn lock_results(&self) -> std::sync::MutexGuard<'_, Vec<Finished>> {
        // A job never panics while holding the lock: it only pushes.
        self.results.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tiles kept, in order.
    pub fn tiles(&self) -> impl Iterator<Item = TileCoord> + '_ {
        self.tiles.keys().copied()
    }

    /// The tile builds submitted and not yet applied or discarded.
    pub fn building(&self) -> usize {
        self.tiles.values().filter(|t| t.job.is_some()).count()
    }

    /// Whether every kept tile is in the navmesh, built from its current inputs.
    pub fn is_current(&self) -> bool {
        self.tiles.values().all(|t| t.built == Some(t.version))
    }

    /// Starts logging finished builds: a test hook, and the per-job log ENG-PHYS-062's
    /// spawning test reads.
    #[doc(hidden)]
    pub fn record_builds(&mut self) {
        self.log.get_or_insert_with(Vec::new);
    }

    /// The builds finished since the last call, in the order step 2 saw them.
    #[doc(hidden)]
    pub fn take_builds(&mut self) -> Vec<TileBuild> {
        self.log.as_mut().map(std::mem::take).unwrap_or_default()
    }
}

fn log_build(log: &mut Option<Vec<TileBuild>>, f: &Finished, added: bool) {
    if let Some(log) = log {
        log.push(TileBuild {
            coord: f.coord,
            thread: f.thread.clone(),
            time: f.time,
            added,
        });
    }
}

#[cfg(test)]
mod tests;
