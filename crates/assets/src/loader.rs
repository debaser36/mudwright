//! Background loading: owning handles, load stages through the worker pool, readiness,
//! load groups, priorities, and failures (ENG-ASSET, Lifetime and memory; Background
//! loading; Failure handling).
//!
//! [`Assets`] is the context the pool applies results to. An apply function never
//! submits a job itself: it queues the next stage, and [`step2`] submits the queue once
//! the frame's results are applied.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use mudwright_core::{JobClass, JobHandle, WorkerPool};

use crate::identity::{AssetId, AssetRef};
use crate::kinds::{Blocks, KindRegistry};
use crate::memory::{Charge, KindMemory};
use crate::package::{Entry, KindId, PackageStack};

/// A loaded asset's runtime value, as its kind's load function made it.
pub type Value = Arc<dyn Any + Send + Sync>;

/// The priority a load runs at; every stage inherits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Streaming prefetch and detail that can wait.
    Background,
    /// What the player waits for.
    Urgent,
}

impl Priority {
    fn class(self) -> JobClass {
        match self {
            Self::Background => JobClass::Background,
            Self::Urgent => JobClass::Urgent,
        }
    }
}

struct Token {
    id: AssetId,
    dropped: Rc<RefCell<Vec<AssetId>>>,
}

impl Drop for Token {
    fn drop(&mut self) {
        self.dropped.borrow_mut().push(self.id);
    }
}

/// An owning handle: the asset stays loaded while one exists. It counts on clone and drop
/// on the main thread only, without atomics, so it is neither `Send` nor `Sync`.
#[derive(Clone)]
pub struct OwningHandle(Rc<Token>);

impl OwningHandle {
    /// The asset's ID.
    pub fn id(&self) -> AssetId {
        self.0.id
    }
}

impl std::fmt::Debug for OwningHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OwningHandle({})", self.0.id)
    }
}

/// An asset's state, as subsystems and load groups read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetState {
    /// Its base part or a dependency's is still loading.
    Loading,
    /// Its base part and its dependencies' are loaded, or failed with a placeholder.
    Ready,
    /// It, or a dependency, failed and its kind has no placeholder: the error of the asset
    /// that failed first.
    Failed(String),
}

/// A part's state; the charges count its bytes against its kind's meter (ENG-ASSET, Lifetime
/// and memory).
#[derive(Debug)]
enum Part {
    Reading {
        blocks: Vec<Option<Vec<u8>>>,
        left: usize,
        /// The blocks read so far.
        charge: Option<Charge>,
    },
    Loading,
    /// The value, counted as the part's bytes unless its subsystem set what it keeps.
    Loaded(Value, Charge),
    Failed(String),
}

impl Part {
    /// Blocks to read, none read yet.
    fn reading(blocks: usize) -> Self {
        Self::Reading {
            blocks: vec![None; blocks],
            left: blocks,
            charge: None,
        }
    }
}

struct Slot {
    name: String,
    generation: u64,
    token: Weak<Token>,
    priority: Priority,
    entry: Option<(usize, Arc<Entry>)>,
    base: Part,
    details: HashMap<usize, Part>,
    dependencies: Vec<OwningHandle>,
    placeholder: bool,
    jobs: Vec<(JobHandle, Stage)>,
    /// The load group whose job limit its own stages count against, if any.
    group: Option<Rc<GroupJobs>>,
    /// In development builds, the cooked asset its parts load from.
    cooked: Option<Arc<crate::package::CookedAsset>>,
    /// No package or source holds it.
    missing: bool,
}

#[derive(Debug, Clone)]
enum Stage {
    Block {
        part: usize,
        index: usize,
        list: Option<usize>,
    },
    Load {
        part: usize,
        bytes: PartBytes,
        list: Option<usize>,
        /// A hot reload: on failure the previous version stays.
        reload: bool,
    },
    /// Cancel a queued job and submit its stage again at the slot's new priority.
    Cancel(JobHandle, Box<Stage>),
}

/// A part's blocks on their way to its load job, which takes them out without copying them,
/// with the charge that counts them. The stage kept for a resubmission shares the cell, so a
/// load cancelled before it ran still has its bytes, and one that ran holds none (ENG-ASSET,
/// Lifetime and memory).
#[derive(Debug, Clone, Default)]
pub(crate) struct PartBytes(Arc<Mutex<Option<(Blocks, Charge)>>>);

impl PartBytes {
    pub(crate) fn new(blocks: Blocks, charge: Charge) -> Self {
        Self(Arc::new(Mutex::new(Some((blocks, charge)))))
    }

    /// One block of `memory`'s kind, counted against it.
    pub(crate) fn counted(bytes: Vec<u8>, memory: &KindMemory) -> Self {
        let charge = memory.charge(bytes.len());
        Self::new(Blocks::counted(vec![bytes], memory.clone()), charge)
    }

    /// The blocks and their charge, once; afterwards empty.
    fn take(&self) -> (Blocks, Option<Charge>) {
        // Taking can't leave the cell half changed, so a poisoned lock holds a valid one.
        let mut cell = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match cell.take() {
            Some((blocks, charge)) => (blocks, Some(charge)),
            None => (Blocks::default(), None),
        }
    }
}

/// The most detail reads one wish list has submitted and unfinished.
pub const LIST_READS: usize = 8;

/// A load group has at most this many jobs per worker submitted and unfinished.
pub const GROUP_JOBS_PER_WORKER: usize = 2;

/// The jobs of one load group submitted and not yet finished (ENG-ASSET, Background loading).
#[derive(Debug, Default)]
struct GroupJobs(Cell<usize>);

/// One submitted job of a group, counted until its apply function runs, or is dropped with
/// the job when it is cancelled.
struct GroupJob(Rc<GroupJobs>);

impl GroupJob {
    fn start(group: &Rc<GroupJobs>) -> Self {
        group.0.set(group.0.get() + 1);
        Self(group.clone())
    }
}

impl Drop for GroupJob {
    fn drop(&mut self) {
        let count = &self.0.0;
        count.set(count.get().saturating_sub(1));
    }
}

/// A subsystem's wish list of detail parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WishListId(usize);

struct WishList {
    priority: Priority,
    wishes: std::collections::VecDeque<(AssetId, usize)>,
    in_flight: usize,
}

/// A block read that finished, to be applied in step 2.
struct BlockRead {
    id: AssetId,
    generation: u64,
    part: usize,
    index: usize,
    list: Option<usize>,
    result: Result<(Vec<u8>, Charge), String>,
    /// Under the detail-delay hook, the time before which a detail block isn't applied.
    due: Option<Instant>,
}

/// A stage to submit at the end of step 2.
struct Next {
    id: AssetId,
    generation: u64,
    stage: Stage,
}

/// The asset runtime: what is requested, loading, and loaded.
pub struct Assets {
    kinds: Arc<KindRegistry>,
    stack: Arc<PackageStack>,
    /// The meter of each registered kind.
    memory: BTreeMap<KindId, KindMemory>,
    slots: crate::identity::IdMap<Slot>,
    dropped: Rc<RefCell<Vec<AssetId>>>,
    outbox: Vec<Next>,
    lists: Vec<WishList>,
    #[cfg(test)]
    read_log: Vec<(usize, AssetId, usize)>,
    next_generation: u64,
    reported: BTreeSet<AssetId>,
    reloaded: Vec<AssetId>,
    /// Test hook: a delay every block read waits before reading.
    read_delay: std::time::Duration,
    /// Test hook: how long after its read is submitted a detail part's block arrives at the
    /// soonest.
    detail_delay: std::time::Duration,
    /// Detail blocks read sooner than the detail-delay hook lets them arrive.
    delayed: Vec<BlockRead>,
    /// The jobs submitted, with their stage and class: the per-job log.
    #[cfg(test)]
    job_log: Vec<(AssetId, &'static str, JobClass)>,
    #[cfg(debug_assertions)]
    dev: Option<dev::DevSource>,
}

impl Assets {
    /// A runtime reading from a package stack.
    pub fn new(kinds: Arc<KindRegistry>, stack: Arc<PackageStack>) -> Self {
        let memory = kinds
            .all()
            .map(|k| (k.id(), KindMemory::default()))
            .collect();
        Self {
            kinds,
            stack,
            memory,
            slots: crate::identity::IdMap::default(),
            dropped: Rc::default(),
            outbox: Vec::new(),
            lists: Vec::new(),
            #[cfg(test)]
            read_log: Vec::new(),
            next_generation: 0,
            reported: BTreeSet::new(),
            reloaded: Vec::new(),
            read_delay: std::time::Duration::ZERO,
            detail_delay: std::time::Duration::ZERO,
            delayed: Vec::new(),
            #[cfg(test)]
            job_log: Vec::new(),
            #[cfg(debug_assertions)]
            dev: None,
        }
    }

    /// Requests an asset: returns an owning handle at once, starting the load on the first
    /// request and sharing it on later ones (ENG-ASSET-015, ENG-ASSET-016). A later request
    /// at a higher priority raises the load. An asset that doesn't exist is a failed asset,
    /// logged once (ENG-ASSET-052).
    pub fn request(&mut self, asset: &AssetRef, priority: Priority) -> OwningHandle {
        let handle = self.request_optional(asset, priority);
        self.report_missing(handle.id());
        handle
    }

    /// [`Self::request`] for an asset that may not exist, such as a line's voice clip: its
    /// absence fails it without logging an error.
    pub fn request_optional(&mut self, asset: &AssetRef, priority: Priority) -> OwningHandle {
        let id = asset.id();
        if let Some(slot) = self.slots.get(&id)
            && let Some(token) = slot.token.upgrade()
        {
            self.raise(id, priority);
            return OwningHandle(token);
        }
        let token = Rc::new(Token {
            id,
            dropped: self.dropped.clone(),
        });
        let generation = self.next_generation;
        self.next_generation += 1;
        let entry = self.stack.locate(id);
        #[cfg(debug_assertions)]
        if let Some(dev) = &self.dev
            && (entry.is_none() || dev.mod_provides(asset))
        {
            return self.request_dev(asset, priority, token);
        }
        let placeholder = entry
            .as_ref()
            .and_then(|(_, e)| self.kinds.by_id(e.kind))
            .is_some_and(|k| k.placeholder);
        let mut slot = Slot {
            name: asset.to_string(),
            generation,
            token: Rc::downgrade(&token),
            priority,
            entry: entry.clone(),
            base: Part::Loading,
            details: HashMap::new(),
            dependencies: Vec::new(),
            placeholder,
            jobs: Vec::new(),
            group: None,
            cooked: None,
            missing: false,
        };
        match entry {
            None => {
                // A request for an asset that doesn't exist is a failed asset (ENG-ASSET-052).
                slot.base = Part::Failed(format!("the asset `{asset}` doesn't exist"));
                slot.missing = true;
            }
            Some((_, e)) => {
                slot.base = self.start_part(id, generation, &e, 0);
                let deps: Vec<AssetId> = e.dependencies.clone();
                self.slots.insert(id, slot);
                for dep in deps {
                    let handle = match self.stack.locate(dep) {
                        Some((_, e)) => match AssetRef::parse(&e.name) {
                            Ok(r) => self.request(&r, priority),
                            Err(_) => self.request_id(dep, &e.name, priority),
                        },
                        None => self.request_id(dep, &format!("{dep}"), priority),
                    };
                    if let Some(s) = self.slots.get_mut(&id) {
                        s.dependencies.push(handle);
                    }
                }
                return OwningHandle(token);
            }
        }
        self.slots.insert(id, slot);
        OwningHandle(token)
    }

    fn request_id(&mut self, id: AssetId, name: &str, priority: Priority) -> OwningHandle {
        let token = Rc::new(Token {
            id,
            dropped: self.dropped.clone(),
        });
        let generation = self.next_generation;
        self.next_generation += 1;
        self.slots.insert(
            id,
            Slot {
                name: name.to_owned(),
                generation,
                token: Rc::downgrade(&token),
                priority,
                entry: None,
                base: Part::Failed(format!("the asset `{name}` doesn't exist")),
                details: HashMap::new(),
                dependencies: Vec::new(),
                placeholder: false,
                jobs: Vec::new(),
                group: None,
                cooked: None,
                missing: true,
            },
        );
        self.report_missing(id);
        OwningHandle(token)
    }

    /// Logs that a requested asset doesn't exist, once per asset.
    fn report_missing(&mut self, id: AssetId) {
        if let Some(slot) = self.slots.get(&id)
            && slot.missing
            && let Part::Failed(error) = &slot.base
            && self.reported.insert(id)
        {
            log::error!("{error}");
        }
    }

    /// Queues the block reads of one part.
    fn start_part(&mut self, id: AssetId, generation: u64, entry: &Entry, part: usize) -> Part {
        let Some(p) = entry.parts.get(part) else {
            return Part::Failed(format!("`{}` has no part {part}", entry.name));
        };
        if p.blocks.is_empty() {
            self.outbox.push(Next {
                id,
                generation,
                stage: Stage::Load {
                    part,
                    bytes: PartBytes::default(),
                    list: None,
                    reload: false,
                },
            });
            return Part::Loading;
        }
        for index in 0..p.blocks.len() {
            self.outbox.push(Next {
                id,
                generation,
                stage: Stage::Block {
                    part,
                    index,
                    list: None,
                },
            });
        }
        Part::reading(p.blocks.len())
    }

    /// Raises a load to a higher priority: its queued jobs are cancelled and submitted
    /// again at that level, in every stage (ENG-ASSET-043). Dependencies follow.
    pub fn raise(&mut self, id: AssetId, priority: Priority) {
        let Some(slot) = self.slots.get_mut(&id) else {
            return;
        };
        if priority <= slot.priority {
            return;
        }
        slot.priority = priority;
        let generation = slot.generation;
        let jobs = std::mem::take(&mut slot.jobs);
        let deps: Vec<AssetId> = slot.dependencies.iter().map(OwningHandle::id).collect();
        // Cancelling happens in `submit`, which has the pool: mark the jobs for resubmission.
        let (detail, jobs): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|(_, stage)| {
            matches!(
                stage,
                Stage::Block { list: Some(_), .. } | Stage::Load { list: Some(_), .. }
            )
        });
        if let Some(s) = self.slots.get_mut(&id) {
            s.jobs = detail;
        }
        for (job, stage) in jobs {
            self.outbox.push(Next {
                id,
                generation,
                stage: Stage::Cancel(job, Box::new(stage)),
            });
        }
        for dep in deps {
            self.raise(dep, priority);
        }
    }

    /// The state of an asset (ENG-ASSET-017): ready once its base part and its
    /// dependencies' base parts are loaded, or failed on a placeholder.
    pub fn state(&self, id: AssetId) -> AssetState {
        let mut seen = BTreeSet::new();
        self.state_inner(id, &mut seen)
    }

    fn state_inner(&self, id: AssetId, seen: &mut BTreeSet<AssetId>) -> AssetState {
        if !seen.insert(id) {
            return AssetState::Ready;
        }
        let Some(slot) = self.slots.get(&id) else {
            return AssetState::Failed(format!("the asset {id} isn't requested"));
        };
        let own = match &slot.base {
            Part::Loaded(..) => AssetState::Ready,
            Part::Failed(_) if slot.placeholder => AssetState::Ready,
            Part::Failed(e) => AssetState::Failed(e.clone()),
            _ => AssetState::Loading,
        };
        if let AssetState::Failed(_) = own {
            return own;
        }
        let mut state = own;
        for dep in &slot.dependencies {
            match self.state_inner(dep.id(), seen) {
                AssetState::Failed(e) => return AssetState::Failed(e),
                AssetState::Loading => state = AssetState::Loading,
                AssetState::Ready => {}
            }
        }
        state
    }

    /// The error of an asset whose base part failed, also one shown on its placeholder.
    pub fn error(&self, id: AssetId) -> Option<String> {
        match &self.slots.get(&id)?.base {
            Part::Failed(e) => Some(e.clone()),
            _ => None,
        }
    }

    /// The priority an asset's load runs at, if it is requested.
    pub fn priority(&self, id: AssetId) -> Option<Priority> {
        self.slots.get(&id).map(|s| s.priority)
    }

    /// The loaded base value of an asset; `None` while loading or when it failed, so the
    /// owning subsystem uses the placeholder.
    pub fn value(&self, id: AssetId) -> Option<Value> {
        match &self.slots.get(&id)?.base {
            Part::Loaded(v, _) => Some(v.clone()),
            _ => None,
        }
    }

    /// The meter of a registered kind: the RAM its blocks being read, parts being loaded, and
    /// loaded values hold, and what its subsystems count against it (ENG-ASSET, Lifetime and
    /// memory).
    pub fn memory(&self, kind: KindId) -> Option<&KindMemory> {
        self.memory.get(&kind)
    }

    /// Sets the RAM an asset's loaded base value counts, which is its base part's bytes until
    /// then: for a value that handed data over to the subsystems that count it themselves.
    pub fn set_value_memory(&mut self, id: AssetId, bytes: usize) {
        if let Some(Part::Loaded(_, charge)) = self.slots.get_mut(&id).map(|s| &mut s.base) {
            charge.set(bytes);
        }
    }

    /// The meter of `kind`, or a meter of its own for a kind that isn't registered.
    pub(crate) fn kind_memory(&self, kind: Option<KindId>) -> KindMemory {
        kind.and_then(|k| self.memory.get(&k))
            .cloned()
            .unwrap_or_default()
    }

    /// Whether an asset is in memory: requested and not unloaded.
    pub fn is_loaded(&self, id: AssetId) -> bool {
        self.slots.contains_key(&id)
    }

    /// The number of assets in memory.
    pub fn loaded_count(&self) -> usize {
        self.slots.len()
    }

    fn fail(&mut self, id: AssetId, part: usize, error: String) {
        let Some(slot) = self.slots.get_mut(&id) else {
            return;
        };
        if part == 0 {
            if slot.placeholder && self.reported.insert(id) {
                log::error!("{error}; the placeholder is used for `{}`", slot.name);
            } else if !slot.placeholder {
                log::error!("{error}");
            }
            slot.base = Part::Failed(error);
        } else {
            // A failed detail part leaves the asset at the detail it has (ENG-ASSET-024),
            // reported once per asset.
            if self.reported.insert(id) {
                log::error!("{error}");
            }
            slot.details.insert(part, Part::Failed(error));
        }
    }

    /// A block read finished; a detail block that the detail-delay hook holds back waits for
    /// [`Self::apply_delayed`].
    fn block_read(&mut self, read: BlockRead) {
        if read.due.is_some_and(|due| Instant::now() < due) {
            self.delayed.push(read);
        } else {
            self.block_done(read);
        }
    }

    /// Applies the delayed detail blocks that are due.
    fn apply_delayed(&mut self) {
        if self.delayed.is_empty() {
            return;
        }
        let now = Instant::now();
        let (due, wait): (Vec<BlockRead>, Vec<BlockRead>) = std::mem::take(&mut self.delayed)
            .into_iter()
            .partition(|r| r.due.is_none_or(|due| due <= now));
        self.delayed = wait;
        for read in due {
            self.block_done(read);
        }
    }

    fn block_done(&mut self, read: BlockRead) {
        let BlockRead {
            id,
            generation,
            part,
            index,
            list,
            result,
            ..
        } = read;
        if let Some(l) = list.and_then(|l| self.lists.get_mut(l)) {
            l.in_flight = l.in_flight.saturating_sub(1);
        }
        let Some(slot) = self
            .slots
            .get_mut(&id)
            .filter(|s| s.generation == generation)
        else {
            return;
        };
        let state = if part == 0 {
            &mut slot.base
        } else {
            match slot.details.get_mut(&part) {
                Some(p) => p,
                None => return,
            }
        };
        let (bytes, read) = match result {
            Ok(b) => b,
            Err(e) => {
                if !matches!(state, Part::Failed(_)) {
                    self.fail(id, part, e);
                }
                return;
            }
        };
        let Part::Reading {
            blocks,
            left,
            charge,
        } = state
        else {
            return;
        };
        blocks[index] = Some(bytes);
        match charge {
            Some(c) => c.absorb(read),
            None => *charge = Some(read),
        }
        *left -= 1;
        if *left == 0 {
            // The blocks go to the load job as they are: concatenating them here would copy the
            // part on the main thread and hold it twice.
            let blocks: Vec<Vec<u8>> = blocks.iter_mut().filter_map(Option::take).collect();
            let charge = charge.take();
            *state = Part::Loading;
            let memory = self.kind_memory(self.kind_of(id));
            let charge = charge.unwrap_or_else(|| memory.charge(0));
            self.outbox.push(Next {
                id,
                generation,
                stage: Stage::Load {
                    part,
                    bytes: PartBytes::new(Blocks::counted(blocks, memory), charge),
                    list,
                    reload: false,
                },
            });
        }
    }

    fn load_done(
        &mut self,
        id: AssetId,
        generation: u64,
        part: usize,
        result: Result<(Value, Charge), String>,
    ) {
        if !self
            .slots
            .get(&id)
            .is_some_and(|s| s.generation == generation)
        {
            return;
        }
        // A failed asset that a changed source retried replaces its placeholder: its
        // subsystem swaps it in as it does a reload (ENG-ASSET-048).
        #[cfg(debug_assertions)]
        let retried = part == 0 && self.dev.as_mut().is_some_and(|d| d.forget_retry(id));
        #[cfg(not(debug_assertions))]
        let retried = false;
        match result {
            Err(e) => self.fail(id, part, e),
            Ok((value, charge)) => {
                if let Some(slot) = self.slots.get_mut(&id) {
                    if part == 0 {
                        slot.base = Part::Loaded(value, charge);
                        if retried {
                            self.note_reloaded(id);
                        }
                    } else {
                        slot.details.insert(part, Part::Loaded(value, charge));
                    }
                }
            }
        }
    }

    /// A reloaded version finished loading: swap it in, dropping the detail parts, or keep
    /// the previous version and report the error (ENG-ASSET-038).
    fn reload_done(
        &mut self,
        id: AssetId,
        generation: u64,
        result: Result<(Value, Charge), String>,
    ) {
        let Some(slot) = self
            .slots
            .get_mut(&id)
            .filter(|s| s.generation == generation)
        else {
            return;
        };
        match result {
            Ok((value, charge)) => {
                slot.base = Part::Loaded(value, charge);
                slot.details.clear();
                log::info!("reloaded `{}`", slot.name);
                self.note_reloaded(id);
            }
            Err(e) => log::error!("{e}; the previous version stays"),
        }
    }

    /// Test hook: delays every block read on its worker, as a slow disk would.
    pub fn set_read_delay(&mut self, delay: std::time::Duration) {
        self.read_delay = delay;
    }

    /// Test hook: each detail part's blocks arrive `delay` after their reads are submitted at
    /// the soonest, as from a disk slow for detail parts alone (ENG-ASSET-029). Unlike
    /// [`Self::set_read_delay`], no worker waits: a block read sooner is held back in step 2
    /// until then, so base parts keep every worker.
    pub fn set_detail_read_delay(&mut self, delay: std::time::Duration) {
        self.detail_delay = delay;
    }

    /// The assets of `kinds` whose contents a hot reload swapped since the last call, and
    /// failed ones a changed source retried that have loaded, so the subsystem that owns those
    /// kinds swaps in the new contents and requests detail parts again. Assets of other kinds
    /// stay listed for their own subsystems.
    pub fn take_reloaded(&mut self, kinds: &[KindId]) -> Vec<AssetId> {
        let listed = std::mem::take(&mut self.reloaded);
        let (taken, kept): (Vec<AssetId>, Vec<AssetId>) = listed
            .into_iter()
            .filter(|id| self.slots.contains_key(id))
            .partition(|&id| self.kind_of(id).is_some_and(|k| kinds.contains(&k)));
        self.reloaded = kept;
        taken
    }

    /// Lists a swapped or retried asset for [`Self::take_reloaded`], once.
    fn note_reloaded(&mut self, id: AssetId) {
        if !self.reloaded.contains(&id) {
            self.reloaded.push(id);
        }
    }

    /// The kind of a requested asset, from its package entry or its cook.
    fn kind_of(&self, id: AssetId) -> Option<KindId> {
        let slot = self.slots.get(&id)?;
        slot.entry
            .as_ref()
            .map(|(_, e)| e.kind)
            .or(slot.cooked.as_ref().map(|c| c.kind))
    }

    /// Unloads assets whose last owning handle is gone (ENG-ASSET-014); runs in step 2.
    fn unload_dropped(&mut self, pool: &mut WorkerPool<Assets>) {
        loop {
            let ids: Vec<AssetId> = self.dropped.borrow_mut().drain(..).collect();
            if ids.is_empty() {
                return;
            }
            for id in ids {
                let alive = self
                    .slots
                    .get(&id)
                    .is_some_and(|s| s.token.strong_count() > 0);
                if alive {
                    continue;
                }
                if let Some(slot) = self.slots.remove(&id) {
                    #[cfg(debug_assertions)]
                    if let Some(dev) = self.dev.as_mut() {
                        dev.forget_retry(id);
                    }
                    for (job, stage) in slot.jobs {
                        // A cancelled detail read gives its wish list the read back.
                        if pool.cancel(job)
                            && let Stage::Block { list: Some(l), .. } = stage
                            && let Some(list) = self.lists.get_mut(l)
                        {
                            list.in_flight = list.in_flight.saturating_sub(1);
                        }
                    }
                    // Dropping the slot drops its dependencies' handles in turn.
                    drop(slot.dependencies);
                }
            }
        }
    }

    /// Starts detail reads from each wish list's front, up to its read limit.
    fn fill_lists(&mut self) {
        for l in 0..self.lists.len() {
            while self.lists[l].in_flight < LIST_READS {
                let Some((id, part)) = self.lists[l].wishes.pop_front() else {
                    break;
                };
                let Some(slot) = self.slots.get_mut(&id) else {
                    continue;
                };
                if slot.details.contains_key(&part) {
                    continue;
                }
                if let Some(cooked) = slot.cooked.clone() {
                    let Some(bytes) = cooked.parts.get(part) else {
                        continue;
                    };
                    let generation = slot.generation;
                    slot.details.insert(part, Part::Loading);
                    let memory = self.kind_memory(Some(cooked.kind));
                    self.outbox.push(Next {
                        id,
                        generation,
                        stage: Stage::Load {
                            part,
                            bytes: PartBytes::counted(bytes.clone(), &memory),
                            list: Some(l),
                            reload: false,
                        },
                    });
                    continue;
                }
                let Some((_, entry)) = slot.entry.clone() else {
                    continue;
                };
                let Some(p) = entry.parts.get(part) else {
                    continue;
                };
                let generation = slot.generation;
                slot.details.insert(part, Part::reading(p.blocks.len()));
                for index in 0..p.blocks.len() {
                    self.lists[l].in_flight += 1;
                    self.outbox.push(Next {
                        id,
                        generation,
                        stage: Stage::Block {
                            part,
                            index,
                            list: Some(l),
                        },
                    });
                }
            }
        }
    }

    /// Creates a subsystem's wish list, at the priority it chooses (ENG-ASSET-045).
    pub fn wish_list(&mut self, priority: Priority) -> WishListId {
        self.lists.push(WishList {
            priority,
            wishes: Default::default(),
            in_flight: 0,
        });
        WishListId(self.lists.len() - 1)
    }

    /// Replaces a wish list with a new ordered one of (asset, detail part) pairs. Reads
    /// already submitted finish; the new list starts as they do (ENG-ASSET-020).
    pub fn set_wishes(&mut self, list: WishListId, wishes: Vec<(AssetId, usize)>) {
        if let Some(l) = self.lists.get_mut(list.0) {
            l.wishes = wishes.into();
        }
    }

    /// A loaded detail part's value.
    pub fn detail(&self, id: AssetId, part: usize) -> Option<Value> {
        match self.slots.get(&id)?.details.get(&part)? {
            Part::Loaded(v, _) => Some(v.clone()),
            _ => None,
        }
    }

    /// Whether a detail part failed to read or load. It stays failed, and a wish for it reads
    /// nothing, until the asset reloads or the part is released.
    pub fn detail_failed(&self, id: AssetId, part: usize) -> bool {
        self.slots
            .get(&id)
            .is_some_and(|s| matches!(s.details.get(&part), Some(Part::Failed(_))))
    }

    /// Puts a loading asset and its loading dependencies under a group's job limit, unless
    /// another group's limit holds them already.
    fn join_group(&mut self, id: AssetId, group: &Rc<GroupJobs>) {
        let mut todo = vec![id];
        while let Some(id) = todo.pop() {
            let Some(slot) = self.slots.get_mut(&id) else {
                continue;
            };
            if slot.group.is_some() || !matches!(slot.base, Part::Reading { .. } | Part::Loading) {
                continue;
            }
            slot.group = Some(group.clone());
            todo.extend(slot.dependencies.iter().map(OwningHandle::id));
        }
    }

    /// Releases a detail part; the asset and its base part stay loaded (ENG-ASSET-019).
    pub fn release_detail(&mut self, id: AssetId, part: usize) {
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.details.remove(&part);
        }
    }

    fn submit(&mut self, pool: &mut WorkerPool<Assets>) {
        self.fill_lists();
        let limit = GROUP_JOBS_PER_WORKER * pool.workers();
        let mut held = Vec::new();
        for next in std::mem::take(&mut self.outbox) {
            let Some(slot) = self
                .slots
                .get(&next.id)
                .filter(|s| s.generation == next.generation)
            else {
                continue;
            };
            let (id, generation) = (next.id, next.generation);
            let stage = match next.stage {
                Stage::Cancel(job, stage) => {
                    if !pool.cancel(job) {
                        // Already running or done: its result still arrives.
                        if let Some(s) = self.slots.get_mut(&id) {
                            s.jobs.retain(|(j, _)| *j != job);
                        }
                        continue;
                    }
                    *stage
                }
                other => other,
            };
            let list_of = |stage: &Stage| match stage {
                Stage::Block { list, .. } | Stage::Load { list, .. } => *list,
                Stage::Cancel(..) => None,
            };
            // A group's own stages wait while it has its limit of jobs unfinished, and keep
            // their order; detail reads count against their wish list instead.
            let group = slot.group.clone().filter(|_| list_of(&stage).is_none());
            if group.as_ref().is_some_and(|g| g.0.get() >= limit) {
                held.push(Next {
                    id,
                    generation,
                    stage,
                });
                continue;
            }
            let counted = group.as_ref().map(GroupJob::start);
            // Detail reads run at their wish list's priority, everything else at the load's.
            let class = list_of(&stage)
                .and_then(|l| self.lists.get(l))
                .map_or(slot.priority, |l| l.priority)
                .class();
            let job = match stage.clone() {
                Stage::Block { part, index, list } => {
                    #[cfg(test)]
                    if let Some(l) = list {
                        self.read_log.push((l, id, part));
                    }
                    let Some((package, entry)) = slot.entry.clone() else {
                        continue;
                    };
                    let stack = self.stack.clone();
                    let memory = self.kind_memory(Some(entry.kind));
                    let delay = self.read_delay;
                    let due = (part > 0 && !self.detail_delay.is_zero())
                        .then(|| Instant::now() + self.detail_delay);
                    #[cfg(test)]
                    self.job_log.push((id, "block", class));
                    pool.submit(
                        class,
                        move || {
                            if !delay.is_zero() {
                                std::thread::sleep(delay);
                            }
                            let p = stack.package(package).ok_or("the package is gone")?;
                            let block = entry
                                .parts
                                .get(part)
                                .and_then(|p| p.blocks.get(index))
                                .copied()
                                .ok_or("no such block")?;
                            let bytes = p.read_block(&entry, &block).map_err(|e| e.to_string())?;
                            let charge = memory.charge(bytes.len());
                            Ok((bytes, charge))
                        },
                        move |result: Result<(Vec<u8>, Charge), String>, assets: &mut Assets| {
                            drop(counted);
                            assets.block_read(BlockRead {
                                id,
                                generation,
                                part,
                                index,
                                list,
                                result,
                                due,
                            });
                        },
                    )
                }
                Stage::Load {
                    part,
                    bytes,
                    reload,
                    ..
                } => {
                    let kind_id = slot
                        .entry
                        .as_ref()
                        .map(|(_, e)| e.kind)
                        .or(slot.cooked.as_ref().map(|c| c.kind));
                    let kind = kind_id
                        .and_then(|k| self.kinds.by_id(k))
                        .and_then(|k| k.load.clone());
                    let memory = self.kind_memory(kind_id);
                    let name = slot.name.clone();
                    #[cfg(test)]
                    self.job_log.push((id, "load", class));
                    pool.submit(
                        class,
                        move || {
                            // The value takes the place of the part's bytes, so the charge that
                            // counted them counts it: a load function that reads the blocks in
                            // order drops each once its contents are in the value.
                            let (blocks, charge) = bytes.take();
                            let charge = charge.unwrap_or_else(|| memory.charge(0));
                            let value = match kind {
                                Some(load) => load(part, blocks)
                                    .map_err(|e| format!("the asset `{name}` failed to load: {e}")),
                                None => Ok(Arc::new(blocks.into_vec()) as Value),
                            };
                            value.map(|v| (v, charge))
                        },
                        move |result: Result<(Value, Charge), String>, assets: &mut Assets| {
                            drop(counted);
                            if reload {
                                assets.reload_done(id, generation, result);
                            } else {
                                assets.load_done(id, generation, part, result);
                            }
                        },
                    )
                }
                Stage::Cancel(..) => continue,
            };
            if let Some(s) = self.slots.get_mut(&id) {
                s.jobs.push((job, stage));
            }
        }
        // Nothing queues a stage while submitting, so the held ones go first next time.
        self.outbox = held;
    }
}

/// Step 2 for assets: applies finished results, unloads assets without owning handles,
/// and submits the stages that results queued.
pub fn step2(pool: &mut WorkerPool<Assets>, assets: &mut Assets) {
    step2_sliced(pool, assets, || true);
}

/// Step 2 within a time slice: `more` is asked before each result, as the frame's step-2
/// slice decides (ENG-ASSET-028); results left over stay queued for the next frame.
pub fn step2_sliced(
    pool: &mut WorkerPool<Assets>,
    assets: &mut Assets,
    more: impl FnMut() -> bool,
) {
    pool.apply_results(assets, more);
    assets.apply_delayed();
    assets.unload_dropped(pool);
    assets.submit(pool);
    #[cfg(debug_assertions)]
    assets.submit_cooks(pool);
}

/// A set of assets requested together, such as everything an area needs. It keeps them
/// loaded until it is dropped (ENG-ASSET-044), and has at most
/// [`GROUP_JOBS_PER_WORKER`] jobs per worker submitted and unfinished, so its jobs never
/// bury an urgent job submitted after them by more than that (ENG-ASSET, Background loading).
#[derive(Debug, Default)]
pub struct LoadGroup {
    handles: Vec<OwningHandle>,
}

impl LoadGroup {
    /// Requests every asset of the group. Assets already loading join its job limit unless
    /// another group's holds them.
    pub fn request(assets: &mut Assets, list: &[AssetRef], priority: Priority) -> Self {
        let jobs = Rc::new(GroupJobs::default());
        let handles = list
            .iter()
            .map(|r| {
                let handle = assets.request(r, priority);
                assets.join_group(handle.id(), &jobs);
                handle
            })
            .collect();
        Self { handles }
    }

    /// Finished assets out of the total; a failed asset counts as finished (ENG-ASSET-018).
    pub fn progress(&self, assets: &Assets) -> (usize, usize) {
        let finished = self
            .handles
            .iter()
            .filter(|h| assets.state(h.id()) != AssetState::Loading)
            .count();
        (finished, self.handles.len())
    }

    /// The assets of the group whose base part failed, with their errors and whether
    /// their kind's placeholder stands in, which makes a failure no load failure
    /// (ENG-ASSET-022, ENG-ASSET-046).
    pub fn failures(&self, assets: &Assets) -> Vec<(AssetId, String, bool)> {
        self.handles
            .iter()
            .filter_map(|h| {
                let placeholder = assets.slots.get(&h.id()).is_some_and(|s| s.placeholder);
                assets.error(h.id()).map(|e| (h.id(), e, placeholder))
            })
            .collect()
    }

    /// Raises every asset of the group, as Hold does for the group the player waits for.
    pub fn raise(&self, assets: &mut Assets, priority: Priority) {
        for h in &self.handles {
            assets.raise(h.id(), priority);
        }
    }
}

#[cfg(debug_assertions)]
mod dev;
#[cfg(debug_assertions)]
pub use dev::DevRoot;
#[cfg(test)]
mod tests;
