//! The worker pool (ENG-CORE, Worker pool). Workers are held by gate jobs, so the queue's
//! order, not thread timing, decides what a test sees.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, ThreadId};

use mudwright_core::{JobClass, JobHandle, WorkerPool};

/// A gate that jobs wait on until the test opens it.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn wait(&self) {
        let (open, cv) = &*self.0;
        let mut open = open.lock().unwrap();
        while !*open {
            open = cv.wait(open).unwrap();
        }
    }

    fn open(&self) {
        let (open, cv) = &*self.0;
        *open.lock().unwrap() = true;
        cv.notify_all();
    }
}

/// What apply functions record: each applied job's tag, and the thread that applied it.
#[derive(Default)]
struct Applied {
    tags: Vec<u32>,
    threads: Vec<ThreadId>,
}

fn record(tag: u32, applied: &mut Applied) {
    applied.tags.push(tag);
    applied.threads.push(thread::current().id());
}

/// Holds every worker with an urgent job waiting on `gate`; returns their handles.
fn block_workers(pool: &mut WorkerPool<Applied>, gate: &Gate) -> Vec<JobHandle> {
    (0..pool.workers())
        .map(|_| {
            let g = gate.clone();
            pool.submit(JobClass::Urgent, move || g.wait(), |(), _| {})
        })
        .collect()
}

/// Applies every result that is pending, waiting for those still running.
fn drain(pool: &mut WorkerPool<Applied>, applied: &mut Applied) {
    while pool.pending() > 0 {
        pool.wait_for_results(1);
        pool.apply_results(applied, || true);
    }
}

// req: ENG-ARCH-042
#[test]
fn the_pool_has_one_worker_fewer_than_the_cores_and_at_least_two() {
    for (cores, workers) in [(12, 11), (3, 2), (2, 2)] {
        let pool = WorkerPool::<()>::with_logical_cores(cores);
        assert_eq!(pool.workers(), workers, "{cores} cores");
    }
}

// req: ENG-CORE-010
#[test]
fn urgent_jobs_start_first_lowest_last_and_each_level_in_submission_order() {
    let mut pool = WorkerPool::<Applied>::new();
    pool.record_starts();
    let gate = Gate::default();
    let blockers = block_workers(&mut pool, &gate);
    let lowest: Vec<JobHandle> = (0..5)
        .map(|i| pool.submit(JobClass::Lowest, move || 2_000 + i, record))
        .collect();
    let background: Vec<JobHandle> = (0..100)
        .map(|i| pool.submit(JobClass::Background, move || i, record))
        .collect();
    let urgent: Vec<JobHandle> = (0..5)
        .map(|i| pool.submit(JobClass::Urgent, move || 1_000 + i, record))
        .collect();
    gate.open();
    let mut applied = Applied::default();
    drain(&mut pool, &mut applied);

    let started: Vec<JobHandle> = pool
        .started()
        .into_iter()
        .filter(|h| !blockers.contains(h))
        .collect();
    let expected: Vec<JobHandle> = urgent
        .iter()
        .chain(&background)
        .chain(&lowest)
        .copied()
        .collect();
    assert_eq!(started, expected);
}

/// Counts jobs that started, so a test can wait until some have.
#[derive(Clone, Default)]
struct Count(Arc<(Mutex<usize>, Condvar)>);

impl Count {
    fn bump(&self) {
        let (n, cv) = &*self.0;
        *n.lock().unwrap() += 1;
        cv.notify_all();
    }

    fn wait_for(&self, at_least: usize) {
        let (n, cv) = &*self.0;
        let mut n = n.lock().unwrap();
        while *n < at_least {
            n = cv.wait(n).unwrap();
        }
    }
}

// req: ENG-PHYS-060, ENG-CORE-010
#[test]
fn long_jobs_leave_one_worker_to_short_ones_whatever_their_level() {
    // Four workers: three long tile builds hold three of them.
    let mut pool = WorkerPool::<Applied>::with_logical_cores(5);
    assert_eq!(pool.workers(), 4);
    pool.record_starts();
    let (tiles_gate, tiles_started) = (Gate::default(), Count::default());
    let tiles: Vec<JobHandle> = (0..3)
        .map(|i| {
            let (g, c) = (tiles_gate.clone(), tiles_started.clone());
            let work = move || {
                c.bump();
                g.wait();
                10 + i
            };
            pool.submit_long(JobClass::Lowest, work, record)
        })
        .collect();
    tiles_started.wait_for(3);
    // A short urgent job holds the fourth while the rest are queued.
    let (short_gate, short_started) = (Gate::default(), Count::default());
    let (g, c) = (short_gate.clone(), short_started.clone());
    let first = pool.submit(
        JobClass::Urgent,
        move || {
            c.bump();
            g.wait();
            20
        },
        record,
    );
    short_started.wait_for(1);
    let cook = pool.submit_long(JobClass::Urgent, || 30, record);
    let prefetch = pool.submit(JobClass::Background, || 31, record);
    let idle = pool.submit(JobClass::Lowest, || 32, record);
    let load = pool.submit(JobClass::Urgent, || 33, record);
    let tile = pool.submit_long(JobClass::Lowest, || 34, record);

    // The fourth worker runs only short jobs: the urgent cook waits, and the urgent load
    // after it starts first.
    short_gate.open();
    pool.wait_for_results(4);
    let mut applied = Applied::default();
    pool.apply_results(&mut applied, || true);
    let after_tiles: Vec<JobHandle> = pool.started()[3..].to_vec();
    assert_eq!(after_tiles, [first, load, prefetch, idle]);
    assert_eq!(pool.peak_long(), 3);

    // Once tile builds finish, the cook starts before the queued tile build.
    tiles_gate.open();
    drain(&mut pool, &mut applied);
    let started = pool.started();
    assert_eq!(started[..3], tiles[..]);
    assert_eq!(started[7..], [cook, tile]);
    assert_eq!(pool.peak_long(), 3);
    let longs = pool.start_log().iter().filter(|s| s.long).count();
    assert_eq!(longs, 5);
}

// req: ENG-CORE-040
#[test]
fn a_cancelled_queued_job_never_runs_and_a_running_one_completes() {
    let mut pool = WorkerPool::<Applied>::new();
    pool.record_starts();
    let gate = Gate::default();
    let blockers = block_workers(&mut pool, &gate);
    let jobs: Vec<JobHandle> = (0..10)
        .map(|i| pool.submit(JobClass::Background, move || i, record))
        .collect();
    for &job in jobs.iter().step_by(2) {
        assert!(pool.cancel(job));
    }
    gate.open();
    let mut applied = Applied::default();
    drain(&mut pool, &mut applied);
    applied.tags.sort_unstable();
    assert_eq!(applied.tags, [1, 3, 5, 7, 9]);
    let ran: Vec<JobHandle> = pool
        .started()
        .into_iter()
        .filter(|h| !blockers.contains(h))
        .collect();
    assert_eq!(
        ran,
        jobs.iter().skip(1).step_by(2).copied().collect::<Vec<_>>()
    );

    // Cancelled while running: it completes and delivers.
    let (started, release) = (Gate::default(), Gate::default());
    let (s, r) = (started.clone(), release.clone());
    let running = pool.submit(
        JobClass::Urgent,
        move || {
            s.open();
            r.wait();
            20
        },
        record,
    );
    started.wait();
    assert!(!pool.cancel(running));
    release.open();
    drain(&mut pool, &mut applied);
    assert_eq!(applied.tags.last(), Some(&20));

    // Cancelled after it finished, before step 2: the output is dropped.
    let finished = pool.submit(JobClass::Urgent, || 30, record);
    pool.wait_for_results(1);
    assert!(pool.cancel(finished));
    assert_eq!(pool.apply_results(&mut applied, || true), 0);
    assert_eq!(applied.tags.last(), Some(&20));
    assert_eq!(pool.pending(), 0);
}

// req: ENG-CORE-041
#[test]
fn results_are_applied_only_when_the_main_thread_applies_them() {
    let mut pool = WorkerPool::<Applied>::new();
    let mut applied = Applied::default();
    pool.submit(JobClass::Urgent, || 7, record);
    // The job finishes during step 3; nothing reaches the context until step 2.
    pool.wait_for_results(1);
    assert!(applied.tags.is_empty());
    assert_eq!(pool.apply_results(&mut applied, || true), 1);
    assert_eq!(applied.tags, [7]);
    assert_eq!(applied.threads, [thread::current().id()]);
}

// req: ENG-CORE-067
#[test]
fn results_apply_in_finishing_order_across_frames() {
    // Ten workers, so all ten jobs run at once and the gates alone set the finishing order.
    let mut pool = WorkerPool::<Applied>::with_logical_cores(11);
    let gates: Vec<Gate> = (0..10).map(|_| Gate::default()).collect();
    for (i, gate) in gates.iter().enumerate() {
        let g = gate.clone();
        pool.submit(
            JobClass::Urgent,
            move || {
                g.wait();
                i as u32
            },
            record,
        );
    }
    let finish_order = [4, 9, 0, 7, 2, 5, 1, 8, 3, 6];
    for (k, &i) in finish_order.iter().enumerate() {
        gates[i].open();
        pool.wait_for_results(k + 1);
    }
    let mut applied = Applied::default();
    let mut per_frame = Vec::new();
    for _ in 0..4 {
        // The step-2 slice, through the test hook, admits three results per frame.
        let mut left = 3;
        per_frame.push(pool.apply_results(&mut applied, || {
            left -= 1;
            left >= 0
        }));
    }
    assert_eq!(per_frame, [3, 3, 3, 1]);
    assert_eq!(applied.tags, finish_order.map(|i| i as u32));
}

// req: ENG-CORE-032
#[test]
fn at_exit_only_running_jobs_save_writes_and_the_log_writer_finish() {
    let mut pool = WorkerPool::<Applied>::new();
    pool.record_starts();
    let gate = Gate::default();
    let blockers = block_workers(&mut pool, &gate);
    let saves: Vec<JobHandle> = (0..3)
        .map(|i| pool.submit(JobClass::SaveWrite, move || 100 + i, record))
        .collect();
    let log = pool.submit(JobClass::LogWriter, || 200, record);
    for i in 0..3 {
        pool.submit(JobClass::Urgent, move || 300 + i, record);
    }
    for i in 0..50 {
        pool.submit(JobClass::Background, move || 400 + i, record);
    }
    pool.shutdown();
    gate.open();
    let mut applied = Applied::default();
    drain(&mut pool, &mut applied);
    applied.tags.sort_unstable();
    assert_eq!(
        applied.tags,
        [100, 101, 102, 200],
        "save results are applied"
    );
    let started: Vec<JobHandle> = pool
        .started()
        .into_iter()
        .filter(|h| !blockers.contains(h))
        .collect();
    let expected: Vec<JobHandle> = saves.iter().copied().chain([log]).collect();
    assert_eq!(started, expected, "no other queued job starts");

    // After Exit is entered, an asset load never starts and a log-writer job runs.
    let load = pool.submit(JobClass::Urgent, || 500, record);
    let late_log = pool.submit(JobClass::LogWriter, || 600, record);
    drain(&mut pool, &mut applied);
    assert_eq!(applied.tags.last(), Some(&600));
    let started = pool.started();
    assert!(started.contains(&late_log) && !started.contains(&load));
    drop(pool); // Joins the workers.
}
