//! The worker pool: jobs run on a fixed set of threads, and their results are applied on the
//! main thread (ENG-CORE, Worker pool; ENG-ARCH, Threading).

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::marker::PhantomData;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle as ThreadHandle};
use std::time::{Duration, Instant};

/// What a job is, which sets its priority level and whether it survives Exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobClass {
    /// Work without which play can't go on, such as an area or asset needed now.
    Urgent,
    /// Everything else, such as streaming prefetch.
    Background,
    /// Below every load priority: work no load waits for, such as navmesh tile builds.
    Lowest,
    /// A save write: urgent, and it finishes at Exit.
    SaveWrite,
    /// The log writer: urgent, and it finishes at Exit.
    LogWriter,
}

impl JobClass {
    /// The index of its priority level: urgent, background, lowest.
    fn level(self) -> usize {
        match self {
            Self::Urgent | Self::SaveWrite | Self::LogWriter => 0,
            Self::Background => 1,
            Self::Lowest => 2,
        }
    }

    fn survives_exit(self) -> bool {
        matches!(self, Self::SaveWrite | Self::LogWriter)
    }
}

/// The handle of a submitted job, through which it can be cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobHandle(u64);

impl JobHandle {
    /// The job's number, unique within its pool and increasing in submission order.
    pub fn id(self) -> u64 {
        self.0
    }
}

/// A job's start, as the start log records it: a test hook and a profiler's per-job log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobStart {
    /// The job.
    pub job: JobHandle,
    /// Its class.
    pub class: JobClass,
    /// Whether it is a long job (see [`WorkerPool::submit_long`]).
    pub long: bool,
    /// How long it was queued, from its submission to its start.
    pub waited: Duration,
}

type Output = Box<dyn Any + Send>;
type Work = Box<dyn FnOnce() -> Output + Send>;
type Apply<C> = Box<dyn FnOnce(Output, &mut C)>;

struct Job {
    class: JobClass,
    /// Its job kind, which names its profiler span (ENG-DIAG, Full profiler).
    kind: &'static str,
    long: bool,
    id: u64,
    submitted: Instant,
    work: Work,
}

/// What a test asked the pool to record.
#[derive(Default)]
struct StartLog {
    starts: Vec<JobStart>,
    /// The most long jobs that ran at once.
    peak_long: usize,
}

#[derive(Default)]
struct Queue {
    /// Queued jobs by level (urgent, background, lowest), short ones and long ones apart.
    levels: [[VecDeque<Job>; 2]; 3],
    /// Long jobs running, and the most that may run at once.
    long_running: usize,
    long_limit: usize,
    /// Workers exit once the queue is empty.
    stop: bool,
    log: Option<StartLog>,
}

impl Queue {
    /// The oldest job of the highest level that may start: a long job waits while the long
    /// limit is reached, and the jobs after it may start first.
    fn take(&mut self) -> Option<Job> {
        let long_ok = self.long_running < self.long_limit;
        let level = self.levels.iter_mut().find_map(|[short, long]| {
            let s = short.front().map(|j| j.id);
            let l = long.front().filter(|_| long_ok).map(|j| j.id);
            match (s, l) {
                (Some(s), Some(l)) if l < s => long.pop_front(),
                (Some(_), _) => short.pop_front(),
                (None, Some(_)) => long.pop_front(),
                (None, None) => None,
            }
        });
        let job = level?;
        if job.long {
            self.long_running += 1;
        }
        if let Some(log) = &mut self.log {
            log.starts.push(JobStart {
                job: JobHandle(job.id),
                class: job.class,
                long: job.long,
                waited: job.submitted.elapsed(),
            });
            log.peak_long = log.peak_long.max(self.long_running);
        }
        Some(job)
    }

    fn remove(&mut self, id: u64) -> bool {
        for queue in self.levels.iter_mut().flatten() {
            if let Some(i) = queue.iter().position(|j| j.id == id) {
                queue.remove(i);
                return true;
            }
        }
        false
    }
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        // A worker that panicked aborts the process (ENG-ARCH, Error handling and panics),
        // so a poisoned lock holds a queue that is still consistent.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The number of workers for a machine with `logical_cores` logical cores: one fewer, and
/// at least two (ENG-ARCH-042).
pub fn worker_count(logical_cores: usize) -> usize {
    logical_cores.saturating_sub(1).max(2)
}

/// The worker pool. Jobs are submitted, cancelled, and applied on the main thread; `C` is
/// the context apply functions receive, which the facade supplies with the world. Not
/// `Send`: it belongs to the main thread.
pub struct WorkerPool<C> {
    shared: Arc<Shared>,
    threads: Vec<ThreadHandle<()>>,
    results: Receiver<(u64, Output)>,
    /// Keeps the results channel open, so receiving never fails while the pool lives.
    _sender: Sender<(u64, Output)>,
    /// The apply function of every job submitted and not yet applied, cancelled, or dropped.
    applies: HashMap<u64, Apply<C>>,
    /// Outputs received and not yet applied, in the order their jobs finished.
    ready: VecDeque<(u64, Output)>,
    next_id: u64,
    exiting: bool,
    main_thread: PhantomData<*const ()>,
}

impl<C> WorkerPool<C> {
    /// A pool sized for this machine's logical cores.
    pub fn new() -> Self {
        let cores = thread::available_parallelism().map_or(1, usize::from);
        Self::with_logical_cores(cores)
    }

    /// A pool sized for `logical_cores` logical cores: a test hook for ENG-ARCH-042, and the
    /// constructor [`WorkerPool::new`] uses.
    pub fn with_logical_cores(logical_cores: usize) -> Self {
        let workers = worker_count(logical_cores);
        let shared = Arc::new(Shared::default());
        shared.lock().long_limit = workers - 1;
        let (sender, results) = mpsc::channel();
        let threads = (0..workers)
            .map(|i| {
                let shared = Arc::clone(&shared);
                let sender = sender.clone();
                thread::Builder::new()
                    .name(format!("worker-{i}"))
                    .spawn(move || work_loop(&shared, &sender))
                    .unwrap_or_else(|e| panic!("can't start worker thread {i}: {e}"))
            })
            .collect();
        Self {
            shared,
            threads,
            results,
            _sender: sender,
            applies: HashMap::new(),
            ready: VecDeque::new(),
            next_id: 0,
            exiting: false,
            main_thread: PhantomData,
        }
    }

    /// The number of worker threads.
    pub fn workers(&self) -> usize {
        self.threads.len()
    }

    /// Submits a job: `work` runs on a worker with owned input, and `apply` receives its
    /// output on the main thread in [`WorkerPool::apply_results`]. After
    /// [`WorkerPool::shutdown`], a job that isn't a save write or the log writer is dropped
    /// at once.
    pub fn submit<O, W, A>(&mut self, class: JobClass, work: W, apply: A) -> JobHandle
    where
        O: Send + 'static,
        W: FnOnce() -> O + Send + 'static,
        A: FnOnce(O, &mut C) + 'static,
    {
        self.enqueue(class, false, work, apply)
    }

    /// Submits a long job, one exempt from the job length limit, such as a cook or a navmesh
    /// tile build. Long jobs of every level together run on at most one fewer worker than the
    /// pool has (ENG-PHYS-060); otherwise it is submitted as [`WorkerPool::submit`] does.
    pub fn submit_long<O, W, A>(&mut self, class: JobClass, work: W, apply: A) -> JobHandle
    where
        O: Send + 'static,
        W: FnOnce() -> O + Send + 'static,
        A: FnOnce(O, &mut C) + 'static,
    {
        self.enqueue(class, true, work, apply)
    }

    fn enqueue<O, W, A>(&mut self, class: JobClass, long: bool, work: W, apply: A) -> JobHandle
    where
        O: Send + 'static,
        W: FnOnce() -> O + Send + 'static,
        A: FnOnce(O, &mut C) + 'static,
    {
        let id = self.next_id;
        self.next_id += 1;
        if self.exiting && !class.survives_exit() {
            return JobHandle(id);
        }
        self.applies.insert(
            id,
            Box::new(
                move |output: Output, context: &mut C| match output.downcast::<O>() {
                    Ok(o) => apply(*o, context),
                    Err(_) => unreachable!("a job's output has the type its work returns"),
                },
            ),
        );
        let job = Job {
            class,
            kind: crate::profiler::job_kind::<W>(),
            long,
            id,
            submitted: Instant::now(),
            work: Box::new(move || Box::new(work()) as Output),
        };
        self.shared.lock().levels[class.level()][usize::from(long)].push_back(job);
        self.shared.wake.notify_one();
        JobHandle(id)
    }

    /// Cancels a job. One still queued never runs and delivers no result; one that finished
    /// has its output dropped and its apply function never runs. A running job isn't
    /// affected. Returns whether the job was cancelled.
    pub fn cancel(&mut self, job: JobHandle) -> bool {
        if self.shared.lock().remove(job.0) {
            self.applies.remove(&job.0);
            return true;
        }
        self.collect();
        if let Some(i) = self.ready.iter().position(|(id, _)| *id == job.0) {
            self.ready.remove(i);
            self.applies.remove(&job.0);
            return true;
        }
        false
    }

    /// Enters Exit: drops every queued job except save writes and the log writer. Running
    /// jobs finish, and their results are still applied.
    pub fn shutdown(&mut self) {
        self.exiting = true;
        let mut queue = self.shared.lock();
        let mut dropped = Vec::new();
        for level in &mut queue.levels {
            for jobs in level {
                for job in std::mem::take(jobs) {
                    if job.class.survives_exit() {
                        jobs.push_back(job);
                    } else {
                        dropped.push(job.id);
                    }
                }
            }
        }
        drop(queue);
        for id in dropped {
            self.applies.remove(&id);
        }
    }

    /// Applies finished results in the order their jobs finished, while `more` allows
    /// another; results left keep their order for the next call. `more` is asked before each
    /// result, so the step-2 time slice can overrun by one result, never split one. Returns
    /// the number applied.
    pub fn apply_results(&mut self, context: &mut C, mut more: impl FnMut() -> bool) -> usize {
        self.collect();
        let mut applied = 0;
        while !self.ready.is_empty() && more() {
            let Some((id, output)) = self.ready.pop_front() else {
                break;
            };
            if let Some(apply) = self.applies.remove(&id) {
                apply(output, context);
                applied += 1;
            }
        }
        applied
    }

    /// The number of jobs submitted whose results are not yet applied, cancelled, or dropped.
    pub fn pending(&self) -> usize {
        self.applies.len()
    }

    /// Blocks until at least `n` finished results wait to be applied: a test hook, so a test
    /// knows a job finished without sleeping.
    #[doc(hidden)]
    pub fn wait_for_results(&mut self, n: usize) {
        self.collect();
        while self.ready.len() < n {
            match self.results.recv() {
                Ok(result) => self.ready.push_back(result),
                Err(_) => unreachable!("the pool holds a sender"),
            }
        }
    }

    /// Starts recording job starts: a test hook for ENG-CORE-010 and ENG-PHYS-060.
    #[doc(hidden)]
    pub fn record_starts(&mut self) {
        self.shared.lock().log = Some(StartLog::default());
    }

    /// The jobs started since [`WorkerPool::record_starts`], in start order.
    #[doc(hidden)]
    pub fn started(&self) -> Vec<JobHandle> {
        self.start_log().into_iter().map(|s| s.job).collect()
    }

    /// The starts since [`WorkerPool::record_starts`], in start order.
    #[doc(hidden)]
    pub fn start_log(&self) -> Vec<JobStart> {
        self.shared
            .lock()
            .log
            .as_ref()
            .map_or_else(Vec::new, |log| log.starts.clone())
    }

    /// The most long jobs that ran at once since [`WorkerPool::record_starts`].
    #[doc(hidden)]
    pub fn peak_long(&self) -> usize {
        self.shared
            .lock()
            .log
            .as_ref()
            .map_or(0, |log| log.peak_long)
    }

    fn collect(&mut self) {
        while let Ok(result) = self.results.try_recv() {
            self.ready.push_back(result);
        }
    }
}

impl<C> Default for WorkerPool<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C> Drop for WorkerPool<C> {
    /// Lets the workers finish the queue, then joins them.
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_all();
        for thread in self.threads.drain(..) {
            // A worker that panicked has aborted the process already.
            let _ = thread.join();
        }
    }
}

fn work_loop(shared: &Shared, results: &Sender<(u64, Output)>) {
    if let Some(name) = thread::current().name() {
        crate::profiler::register_thread(name);
    }
    loop {
        let job = {
            let mut queue = shared.lock();
            loop {
                if let Some(job) = queue.take() {
                    break job;
                }
                if queue.stop {
                    return;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let long = job.long;
        let output = {
            crate::span!(job.kind);
            (job.work)()
        };
        if long {
            shared.lock().long_running -= 1;
            // A long job held back may start now, on a worker that is waiting.
            shared.wake.notify_one();
        }
        // The pool may be gone; its results are then no longer wanted.
        let _ = results.send((job.id, output));
    }
}
