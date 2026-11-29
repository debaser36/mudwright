//! The terrain's physics height field, built on workers in the two stages of ENG-TER (Cooked
//! form and memory): block jobs expand the 16-bit heights into the 32-bit matrix within
//! ENG-ASSET's job length, then one long height field job hands the matrix to parry's
//! constructor and makes the strongest-layer map that the field's hits read. The finished
//! field moves to the main thread, which inserts it without copying. The terrain kind's meter
//! counts the matrix from its allocation, and then the field it becomes (ENG-TER, Cooked form
//! and memory).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mudwright_assets::{Charge, KindMemory};
use mudwright_core::{JobClass, JobHandle, WorkerPool};
use mudwright_physics::{HeightMatrix, ShapeError, TerrainField};
use mudwright_terrain::{LayerMap, Terrain};

/// What a job of the terrain's height field build did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainJobKind {
    /// Expanded a run of columns of the heights (stage 1).
    Expand,
    /// Built the height field from the matrix (stage 2), the one job of the build exempt from
    /// the job length (ENG-TER-034).
    HeightField,
    /// Freed what a hot reload's swap replaced: the old version's height field and the new
    /// version's released grid, hundreds of megabytes for a maximum-size terrain (ENG-TER, Hot
    /// reload). Exempt from the job length like the height field job.
    Release,
}

/// One job of the terrain's height field build, as its per-job log records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainJob {
    /// What it did.
    pub kind: TerrainJobKind,
    /// How long it ran on its worker.
    pub time: Duration,
}

/// A built field with the map of the strongest layer its hits name, and the terrain kind's
/// count of the field.
pub(crate) type Built = Result<(TerrainField, LayerMap, Charge), ShapeError>;

/// A finished job's output.
enum Done {
    Expanded(Duration),
    Field(Duration, Box<Built>),
}

/// The height field build of one terrain.
pub(crate) struct HeightBuild {
    terrain: Arc<Terrain>,
    /// The matrix with its count, until the height field job takes them.
    matrix: Option<(Arc<HeightMatrix>, Charge)>,
    /// Block jobs not finished yet.
    left: usize,
    done: Arc<Mutex<Vec<Done>>>,
    /// Every job submitted, to cancel those still queued when the build is dropped.
    jobs: Vec<JobHandle>,
}

impl HeightBuild {
    /// Submits the block jobs for `terrain` to `pool`, urgent, since the player waits for the
    /// terrain in Loading and Hold; `memory` is the terrain kind's meter.
    pub(crate) fn start<C: 'static>(
        terrain: Arc<Terrain>,
        memory: &KindMemory,
        pool: &mut WorkerPool<C>,
    ) -> Self {
        let matrix = Arc::new(HeightMatrix::new(&terrain));
        let charge = memory.charge(matrix.bytes());
        let done: Arc<Mutex<Vec<Done>>> = Arc::default();
        let blocks = matrix.blocks();
        let left = blocks.len();
        let jobs = blocks
            .into_iter()
            .map(|block| {
                let (terrain, matrix, done) =
                    (Arc::clone(&terrain), Arc::clone(&matrix), Arc::clone(&done));
                pool.submit(
                    JobClass::Urgent,
                    move || {
                        let start = Instant::now();
                        block.expand(&terrain, &matrix);
                        start.elapsed()
                    },
                    move |time, _: &mut C| lock(&done).push(Done::Expanded(time)),
                )
            })
            .collect();
        Self {
            terrain,
            matrix: Some((matrix, charge)),
            left,
            done,
            jobs,
        }
    }

    /// Takes the jobs that finished, recording each in `log`; once every block is expanded,
    /// submits the height field job. Returns the field once that job is done.
    pub(crate) fn poll<C: 'static>(
        &mut self,
        pool: &mut WorkerPool<C>,
        log: &mut Vec<TerrainJob>,
    ) -> Option<Built> {
        let mut built = None;
        for done in std::mem::take(&mut *lock(&self.done)) {
            match done {
                Done::Expanded(time) => {
                    self.left -= 1;
                    log.push(TerrainJob {
                        kind: TerrainJobKind::Expand,
                        time,
                    });
                }
                Done::Field(time, result) => {
                    log.push(TerrainJob {
                        kind: TerrainJobKind::HeightField,
                        time,
                    });
                    built = Some(*result);
                }
            }
        }
        if self.left == 0
            && let Some((matrix, mut charge)) = self.matrix.take()
        {
            let (terrain, done) = (Arc::clone(&self.terrain), Arc::clone(&self.done));
            let job = pool.submit_long(
                JobClass::Urgent,
                move || {
                    let start = Instant::now();
                    // Counted before parry allocates the cells' statuses, so the count is
                    // never below what the job holds.
                    charge.set(matrix.field_bytes());
                    // Every block job dropped its share of the matrix when it ended, before
                    // its result reached the main thread, so this is the only one left.
                    let field = Arc::try_unwrap(matrix)
                        .map_err(|_| ShapeError::HeightField)
                        .and_then(|m| m.finish(&terrain))
                        .map(|field| {
                            charge.set(field.bytes());
                            (field, terrain.layer_map(), charge)
                        });
                    (start.elapsed(), field)
                },
                move |(time, field), _: &mut C| {
                    lock(&done).push(Done::Field(time, Box::new(field)));
                },
            );
            self.jobs.push(job);
        }
        built
    }

    /// The terrain whose field this builds.
    pub(crate) fn terrain(&self) -> &Arc<Terrain> {
        &self.terrain
    }

    /// Cancels the jobs still queued, as a build that is no longer wanted does.
    pub(crate) fn cancel<C>(self, pool: &mut WorkerPool<C>) {
        for job in self.jobs {
            pool.cancel(job);
        }
    }
}

fn lock(done: &Mutex<Vec<Done>>) -> std::sync::MutexGuard<'_, Vec<Done>> {
    // A worker that panicked aborts the process (ENG-ARCH, Error handling and panics), so a
    // poisoned lock holds a list that is still consistent.
    done.lock().unwrap_or_else(PoisonError::into_inner)
}
