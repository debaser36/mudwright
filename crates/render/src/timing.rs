//! Render's timers (ENG-REN, GPU budget): per-pass GPU times from timestamp queries, read
//! back without waiting, and the columns render adds to the per-phase timers, one per row of
//! both budget tables and one per row of ENG-TER's Budget table.
//!
//! A timestamp starts a span of GPU time that lasts until the next one and counts toward a
//! pass, and toward a terrain share of it where one is given. Pass boundaries write their
//! timestamps between passes; terrain's and ground cover's draws write theirs inside the
//! passes that draw them (ENG-TER, Budget), so a share's time also counts toward its pass.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mudwright_core::{DetailTimer, Timers};

use crate::gpu::{FRAMES_IN_FLIGHT, Gpu, GpuBuffer};

/// The rows of the GPU budget table, the passes per-pass GPU times are measured for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpuPass {
    /// Uploads and skinning.
    Uploads,
    /// Shadows.
    Shadows,
    /// Prepass.
    Prepass,
    /// Clusters.
    Clusters,
    /// SSAO.
    Ssao,
    /// Opaque shading.
    OpaqueShading,
    /// Sky.
    Sky,
    /// Transparent, particles, and ribbons.
    Transparent,
    /// Post-processing, including TAA and exposure.
    Post,
    /// Reflections.
    Reflections,
    /// 2D.
    TwoD,
    /// Preview views.
    Previews,
}

/// The number of [`GpuPass`] rows.
pub const GPU_PASSES: usize = 12;

impl GpuPass {
    /// Every pass, in the GPU budget table's order.
    pub const ALL: [Self; GPU_PASSES] = [
        Self::Uploads,
        Self::Shadows,
        Self::Prepass,
        Self::Clusters,
        Self::Ssao,
        Self::OpaqueShading,
        Self::Sky,
        Self::Transparent,
        Self::Post,
        Self::Reflections,
        Self::TwoD,
        Self::Previews,
    ];

    /// The pass's place in [`Self::ALL`].
    pub fn index(self) -> usize {
        self as usize
    }

    /// The pass's column in the per-phase timers.
    pub fn column(self) -> &'static str {
        match self {
            Self::Uploads => "gpu_uploads",
            Self::Shadows => "gpu_shadows",
            Self::Prepass => "gpu_prepass",
            Self::Clusters => "gpu_clusters",
            Self::Ssao => "gpu_ssao",
            Self::OpaqueShading => "gpu_opaque",
            Self::Sky => "gpu_sky",
            Self::Transparent => "gpu_transparent",
            Self::Post => "gpu_post",
            Self::Reflections => "gpu_reflections",
            Self::TwoD => "gpu_2d",
            Self::Previews => "gpu_previews",
        }
    }

    /// The pass's GPU budget at High, 1080p.
    pub fn budget(self) -> Duration {
        let micros = match self {
            Self::Uploads => 500,
            Self::Shadows => 2_500,
            Self::Prepass => 1_000,
            Self::Clusters | Self::Sky => 200,
            Self::Ssao => 800,
            Self::OpaqueShading => 4_500,
            Self::Transparent => 1_700,
            Self::Post => 1_200,
            Self::Reflections | Self::TwoD | Self::Previews => 300,
        };
        Duration::from_micros(micros)
    }
}

/// The rows of ENG-TER's Budget table: terrain's and ground cover's shares of render's budget
/// rows, each with its own column in the per-phase timers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerrainShare {
    /// Terrain in the shadow cascades, a share of [`GpuPass::Shadows`].
    Shadows,
    /// Terrain in the prepass, a share of [`GpuPass::Prepass`].
    Prepass,
    /// Terrain shading, a share of [`GpuPass::OpaqueShading`].
    Shading,
    /// Ground cover's scatter, prepass, and shading, a share of [`GpuPass::OpaqueShading`].
    Cover,
    /// The quadtree walk and culling on the main thread, a share of [`MainPart::Submit`].
    Culling,
}

/// The [`TerrainShare`]s the GPU measures: all but [`TerrainShare::Culling`].
const GPU_SHARES: usize = 4;

impl TerrainShare {
    /// Every share, in the Budget table's order.
    pub const ALL: [Self; 5] = [
        Self::Shadows,
        Self::Prepass,
        Self::Shading,
        Self::Cover,
        Self::Culling,
    ];

    /// The share's column in the per-phase timers.
    pub fn column(self) -> &'static str {
        match self {
            Self::Shadows => "gpu_terrain_shadows",
            Self::Prepass => "gpu_terrain_prepass",
            Self::Shading => "gpu_terrain_shading",
            Self::Cover => "gpu_ground_cover",
            Self::Culling => "terrain_culling",
        }
    }

    /// The share's budget per frame at High, 1080p.
    pub fn budget(self) -> Duration {
        Duration::from_micros(match self {
            Self::Shadows => 500,
            Self::Prepass => 300,
            Self::Shading => 1_000,
            Self::Cover => 800,
            Self::Culling => 200,
        })
    }

    /// The GPU pass it is a share of; `None` for the main thread's culling, a share of
    /// [`MainPart::Submit`].
    pub fn pass(self) -> Option<GpuPass> {
        match self {
            Self::Shadows => Some(GpuPass::Shadows),
            Self::Prepass => Some(GpuPass::Prepass),
            Self::Shading | Self::Cover => Some(GpuPass::OpaqueShading),
            Self::Culling => None,
        }
    }
}

/// One frame's GPU time per pass, and per terrain share.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuTimes {
    /// The frame measured, as [`Gpu::frame`] numbered it.
    pub frame: u64,
    times: [Duration; GPU_PASSES],
    shares: [Duration; GPU_SHARES],
}

impl GpuTimes {
    /// The GPU time of one pass, its terrain shares included.
    pub fn pass(&self, pass: GpuPass) -> Duration {
        self.times[pass.index()]
    }

    /// The GPU time of one terrain share; zero for [`TerrainShare::Culling`], which the main
    /// thread measures (see [`crate::Prepared::terrain_time`]).
    pub fn share(&self, share: TerrainShare) -> Duration {
        self.shares.get(share as usize).copied().unwrap_or_default()
    }

    /// The GPU time of every pass together.
    pub fn total(&self) -> Duration {
        self.times.iter().sum()
    }
}

/// Frames whose timestamps can be in flight or waiting to be read: one more than the frames in
/// flight, so a slot is free again before it is needed.
const SLOTS: usize = FRAMES_IN_FLIGHT + 2;
/// The most timestamps one frame writes.
const MAX_MARKS: u32 = 64;
const BUFFER_BYTES: u64 = MAX_MARKS as u64 * wgpu::QUERY_SIZE as u64;

/// A slot's readback, shared with its map callback.
#[derive(Default)]
enum Readback {
    /// Nothing to read: the slot is free.
    #[default]
    Idle,
    /// Mapping; the callback hasn't run.
    Mapping,
    /// The callback ran: the timestamps, or none when mapping failed.
    Done(Option<Vec<u64>>),
}

struct Slot {
    queries: wgpu::QuerySet,
    resolve: GpuBuffer,
    readback: wgpu::Buffer,
    /// The frame recorded into the slot.
    frame: u64,
    /// The span of each interval: interval `i` runs from timestamp `i` to `i + 1`.
    passes: Vec<Span>,
    state: Arc<Mutex<Readback>>,
}

impl Slot {
    fn state(&self) -> std::sync::MutexGuard<'_, Readback> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a span of GPU time counts toward: a pass, and a terrain share of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    pass: GpuPass,
    share: Option<TerrainShare>,
}

/// Where a timestamp can be written: between passes, or inside a render pass.
pub(crate) trait Stamp {
    /// Writes timestamp `index` of `queries`.
    fn stamp(&mut self, queries: &wgpu::QuerySet, index: u32);
}

impl Stamp for wgpu::CommandEncoder {
    fn stamp(&mut self, queries: &wgpu::QuerySet, index: u32) {
        self.write_timestamp(queries, index);
    }
}

impl Stamp for wgpu::RenderPass<'_> {
    fn stamp(&mut self, queries: &wgpu::QuerySet, index: u32) {
        self.write_timestamp(queries, index);
    }
}

/// Writes a timestamp at each pass boundary of a frame's commands, and around terrain's and
/// ground cover's draws inside passes, and reads the results back in a later frame, without
/// waiting for the GPU.
pub(crate) struct GpuTimer {
    /// Empty when the device has no timestamp queries.
    slots: Vec<Slot>,
    next: usize,
    /// The slot the frame being recorded writes, if it is timed.
    recording: Option<usize>,
    /// Nanoseconds per timestamp tick.
    period: f64,
    latest: Option<GpuTimes>,
    /// The profiler's GPU timeline, which gets each pass as a span (ENG-DIAG, Full profiler).
    timeline: mudwright_core::profiler::GpuTimeline,
}

impl GpuTimer {
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let period = f64::from(gpu.queue().get_timestamp_period());
        let slots = if gpu.has_timestamps() {
            (0..SLOTS)
                .map(|_| Slot {
                    queries: gpu.device().create_query_set(&wgpu::QuerySetDescriptor {
                        label: Some("pass timestamps"),
                        ty: wgpu::QueryType::Timestamp,
                        count: MAX_MARKS,
                    }),
                    resolve: gpu.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("pass timestamps"),
                        size: BUFFER_BYTES,
                        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                        mapped_at_creation: false,
                    }),
                    // Host-visible memory for the readback: not VRAM.
                    readback: gpu.device().create_buffer(&wgpu::BufferDescriptor {
                        label: Some("pass timestamps readback"),
                        size: BUFFER_BYTES,
                        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    }),
                    frame: 0,
                    passes: Vec::with_capacity(MAX_MARKS as usize),
                    state: Arc::default(),
                })
                .collect()
        } else {
            Vec::new()
        };
        Self {
            slots,
            next: 0,
            recording: None,
            period,
            latest: None,
            timeline: mudwright_core::profiler::GpuTimeline::new(),
        }
    }

    /// The GPU times of the newest frame read back.
    pub(crate) fn latest(&self) -> Option<GpuTimes> {
        self.latest
    }

    /// Reads the slots whose readback finished, then starts timing frame `frame` in the next
    /// slot; a frame finds that slot still busy only when readbacks lag, and isn't timed.
    pub(crate) fn begin(&mut self, frame: u64) {
        self.collect();
        self.recording = None;
        let Some(slot) = self.slots.get_mut(self.next) else {
            return;
        };
        if !matches!(*slot.state(), Readback::Idle) {
            return;
        }
        slot.frame = frame;
        slot.passes.clear();
        self.recording = Some(self.next);
        self.next = (self.next + 1) % SLOTS;
    }

    /// Writes a timestamp between passes: the GPU time up to the next one counts toward `pass`.
    pub(crate) fn mark(&mut self, encoder: &mut wgpu::CommandEncoder, pass: GpuPass) {
        self.mark_share(encoder, pass, None);
    }

    /// Writes a timestamp at `at`: the GPU time up to the next one counts toward `pass`, and
    /// toward `share` too if given.
    pub(crate) fn mark_share(
        &mut self,
        at: &mut impl Stamp,
        pass: GpuPass,
        share: Option<TerrainShare>,
    ) {
        let Some(slot) = self.recording.and_then(|i| self.slots.get_mut(i)) else {
            return;
        };
        // One timestamp stays free for the frame's end.
        let index = slot.passes.len() as u32;
        if index + 1 >= MAX_MARKS {
            return;
        }
        let span = Span { pass, share };
        if slot.passes.last() == Some(&span) {
            return;
        }
        at.stamp(&slot.queries, index);
        slot.passes.push(span);
    }

    /// Writes the frame's last timestamp and copies the frame's timestamps for reading;
    /// returns whether [`Self::start_readback`] has something to read once it is submitted.
    pub(crate) fn finish(&mut self, encoder: &mut wgpu::CommandEncoder) -> bool {
        let Some(slot) = self.recording.and_then(|i| self.slots.get_mut(i)) else {
            return false;
        };
        if slot.passes.is_empty() {
            self.recording = None;
            return false;
        }
        let marks = slot.passes.len() as u32 + 1;
        encoder.write_timestamp(&slot.queries, marks - 1);
        encoder.resolve_query_set(&slot.queries, 0..marks, &slot.resolve.buffer, 0);
        encoder.copy_buffer_to_buffer(
            &slot.resolve.buffer,
            0,
            &slot.readback,
            0,
            u64::from(marks) * u64::from(wgpu::QUERY_SIZE),
        );
        true
    }

    /// Maps the recorded slot's readback without waiting: the callback runs in a later
    /// frame's [`Gpu::begin_frame`].
    pub(crate) fn start_readback(&mut self) {
        let Some(slot) = self.recording.take().and_then(|i| self.slots.get_mut(i)) else {
            return;
        };
        let marks = slot.passes.len() + 1;
        *slot.state() = Readback::Mapping;
        let state = Arc::clone(&slot.state);
        let mapped = slot.readback.clone();
        slot.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let ticks = result.ok().and_then(|()| {
                    let view = mapped.slice(..).get_mapped_range().ok()?;
                    let ticks = view
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .take(marks)
                        .map(|b| u64::from_le_bytes(*b))
                        .collect();
                    drop(view);
                    mapped.unmap();
                    Some(ticks)
                });
                *state.lock().unwrap_or_else(PoisonError::into_inner) = Readback::Done(ticks);
            });
    }

    /// Turns finished readbacks into GPU times and frees their slots.
    fn collect(&mut self) {
        for slot in &mut self.slots {
            let ticks = {
                let mut state = slot.state();
                match std::mem::take(&mut *state) {
                    Readback::Done(ticks) => ticks,
                    other => {
                        *state = other;
                        continue;
                    }
                }
            };
            let Some(ticks) = ticks else { continue };
            let mut times = GpuTimes {
                frame: slot.frame,
                ..GpuTimes::default()
            };
            for (span, pair) in slot.passes.iter().zip(ticks.windows(2)) {
                let nanos = pair[1].saturating_sub(pair[0]) as f64 * self.period;
                let time = Duration::from_nanos(nanos as u64);
                times.times[span.pass.index()] += time;
                if let Some(share) = span.share.and_then(|s| times.shares.get_mut(s as usize)) {
                    *share += time;
                }
            }
            if mudwright_core::profiler::ENABLED {
                for (pass, start, end) in pass_spans(&slot.passes, &ticks) {
                    self.timeline
                        .span(pass.column(), start, end, self.period as f32);
                }
            }
            if self.latest.is_none_or(|l| l.frame < times.frame) {
                self.latest = Some(times);
            }
        }
    }
}

/// The profiler's GPU spans of a frame: each run of intervals of one pass, its terrain shares
/// included, from its first timestamp to the one after its last interval.
fn pass_spans(passes: &[Span], ticks: &[u64]) -> Vec<(GpuPass, u64, u64)> {
    let mut spans: Vec<(GpuPass, u64, u64)> = Vec::new();
    for (span, pair) in passes.iter().zip(ticks.windows(2)) {
        match spans.last_mut() {
            Some((pass, _, end)) if *pass == span.pass => *end = pair[1],
            _ => spans.push((span.pass, pair[0], pair[1])),
        }
    }
    spans
}

/// Render's main-thread work, the rows of the main-thread budget table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainPart {
    /// Render-extract.
    Extract,
    /// Wanted mip levels.
    WantedLevels,
    /// Culling, sorting, and recording GPU commands.
    Submit,
}

impl MainPart {
    /// Every part, in the main-thread budget table's order.
    pub const ALL: [Self; 3] = [Self::Extract, Self::WantedLevels, Self::Submit];

    /// The part's column in the per-phase timers.
    pub fn column(self) -> &'static str {
        match self {
            Self::Extract => "render_extract",
            Self::WantedLevels => "wanted_levels",
            Self::Submit => "render_submit",
        }
    }

    /// The part's main-thread budget per frame.
    pub fn budget(self) -> Duration {
        Duration::from_micros(match self {
            Self::Extract => 1_200,
            Self::WantedLevels => 300,
            Self::Submit => 2_500,
        })
    }
}

/// Render's columns in the per-phase timers: one per GPU pass, one per main-thread part, then
/// one per terrain share.
#[derive(Debug, Clone, Copy)]
pub struct RenderTimers {
    gpu: [DetailTimer; GPU_PASSES],
    main: [DetailTimer; 3],
    terrain: [DetailTimer; 5],
}

impl RenderTimers {
    /// Registers render's columns; `None` when the timers refuse one (a capture is running, or
    /// too many detail timers exist).
    pub fn register(timers: &mut Timers) -> Option<Self> {
        let gpu: Vec<DetailTimer> = GpuPass::ALL
            .iter()
            .map(|p| timers.register_detail(p.column()))
            .collect::<Option<_>>()?;
        let main: Vec<DetailTimer> = MainPart::ALL
            .iter()
            .map(|p| timers.register_detail(p.column()))
            .collect::<Option<_>>()?;
        let terrain: Vec<DetailTimer> = TerrainShare::ALL
            .iter()
            .map(|s| timers.register_detail(s.column()))
            .collect::<Option<_>>()?;
        Some(Self {
            gpu: gpu.try_into().ok()?,
            main: main.try_into().ok()?,
            terrain: terrain.try_into().ok()?,
        })
    }

    /// Adds main-thread time of `part` to the running frame.
    pub fn add(&self, timers: &mut Timers, part: MainPart, time: Duration) {
        timers.add_detail(self.main[part as usize], time);
    }

    /// Sets the running frame's GPU columns to `times`, the newest GPU times read back (see
    /// [`crate::Passes::gpu_times`]).
    pub fn add_gpu(&self, timers: &mut Timers, times: &GpuTimes) {
        for pass in GpuPass::ALL {
            timers.add_detail(self.gpu[pass.index()], times.pass(pass));
        }
        for share in TerrainShare::ALL.into_iter().filter(|s| s.pass().is_some()) {
            timers.add_detail(self.terrain[share as usize], times.share(share));
        }
    }

    /// Adds the main-thread time of the terrain's quadtree walk and culling to the running
    /// frame (see [`crate::Prepared::terrain_time`]).
    pub fn add_terrain_culling(&self, timers: &mut Timers, time: Duration) {
        timers.add_detail(self.terrain[TerrainShare::Culling as usize], time);
    }
}

#[cfg(test)]
mod tests;
