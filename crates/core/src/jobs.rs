//! The worker pool: jobs run on a fixed set of threads, and their results are applied on the
//! main thread (ENG-CORE, Worker pool; ENG-ARCH, Threading).

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::marker::PhantomData;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle as ThreadHandle};

/// What a job is, which sets its priority level and whether it survives Exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobClass {
    /// Work without which play can't go on, such as an area or asset needed now.
    Urgent,
    /// Everything else, such as streaming prefetch.
    Background,
    /// A save write: urgent, and it finishes at Exit.
    SaveWrite,
    /// The log writer: urgent, and it finishes at Exit.
    LogWriter,
}

impl JobClass {
    fn is_urgent(self) -> bool {
        self != Self::Background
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

type Output = Box<dyn Any + Send>;
type Work = Box<dyn FnOnce() -> Output + Send>;
type Apply<C> = Box<dyn FnOnce(Output, &mut C)>;

struct Job {
    class: JobClass,
    id: u64,
    work: Work,
}

#[derive(Default)]
struct Queue {
    urgent: VecDeque<Job>,
    background: VecDeque<Job>,
    /// Workers exit once the queue is empty.
    stop: bool,
    /// The order jobs started in, when a test asks for it.
    start_log: Option<Vec<u64>>,
}

impl Queue {
    fn take(&mut self) -> Option<Job> {
        let job = self
            .urgent
            .pop_front()
            .or_else(|| self.background.pop_front())?;
        if let Some(log) = &mut self.start_log {
            log.push(job.id);
        }
        Some(job)
    }

    fn remove(&mut self, id: u64) -> bool {
        for level in [&mut self.urgent, &mut self.background] {
            if let Some(i) = level.iter().position(|j| j.id == id) {
                level.remove(i);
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
        let shared = Arc::new(Shared::default());
        let (sender, results) = mpsc::channel();
        let threads = (0..worker_count(logical_cores))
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
            id,
            work: Box::new(move || Box::new(work()) as Output),
        };
        let mut queue = self.shared.lock();
        if class.is_urgent() {
            queue.urgent.push_back(job);
        } else {
            queue.background.push_back(job);
        }
        drop(queue);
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
        let mut dropped: Vec<u64> = queue.background.drain(..).map(|j| j.id).collect();
        let urgent = std::mem::take(&mut queue.urgent);
        for job in urgent {
            if job.class.survives_exit() {
                queue.urgent.push_back(job);
            } else {
                dropped.push(job.id);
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

    /// Starts recording the order in which jobs start: a test hook for ENG-CORE-010.
    #[doc(hidden)]
    pub fn record_starts(&mut self) {
        self.shared.lock().start_log = Some(Vec::new());
    }

    /// The jobs started since [`WorkerPool::record_starts`], in start order.
    #[doc(hidden)]
    pub fn started(&self) -> Vec<JobHandle> {
        self.shared
            .lock()
            .start_log
            .iter()
            .flatten()
            .map(|&id| JobHandle(id))
            .collect()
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
        let output = (job.work)();
        // The pool may be gone; its results are then no longer wanted.
        let _ = results.send((job.id, output));
    }
}
