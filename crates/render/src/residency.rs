//! The texture residency policy (ENG-REN, Texture residency and VRAM; ADR-0007): which mip
//! levels each texture should have loaded, the texture pool they must fit in, and the detail
//! parts to request and release each frame.
//!
//! The policy only decides. Render's GPU side hands its requests to the assets crate as a wish
//! list, reports each level that arrives, and frees the levels it releases.

use mudwright_core::Handle;

use crate::scene::Slots;
use crate::warn;

/// Kind marker of [`TextureHandle`].
pub enum TextureKind {}
/// A texture known to the residency policy.
pub type TextureHandle = Handle<TextureKind>;

/// One mebibyte.
pub const MIB: u64 = 1 << 20;
/// VRAM that render can't count: swapchain images, driver and wgpu allocations, the pipeline
/// cache.
pub const VRAM_RESERVE: u64 = 300 * MIB;
/// Dedicated video memory left to other applications.
pub const OTHER_APPLICATIONS: u64 = 512 * MIB;
/// The largest side of the finest mip level in a texture's base part.
pub const BASE_SIDE: u32 = 128;
/// Seconds without a visible user after which a texture wants its base part only.
pub const UNWANTED_AFTER: f64 = 2.0;
/// Seconds a level stays loaded after it arrives before it may be released for room.
pub const MIN_STAY: f64 = 5.0;
/// The share of the pool that must be free besides a finer level before coarsening is undone.
pub const REFINE_MARGIN: f64 = 0.05;
/// Frames over which visible objects estimate their wanted levels in rotation.
pub const WANT_FRAMES: usize = 4;

/// The VRAM budget for a card with `dedicated` bytes of video memory and the texture quality
/// setting's cap, if it sets one.
pub fn vram_budget(dedicated: u64, cap: Option<u64>) -> u64 {
    let full = dedicated.saturating_sub(OTHER_APPLICATIONS + VRAM_RESERVE);
    cap.map_or(full, |c| c.min(full))
}

/// The finest mip level an object wants of a texture: from its distance in meters, the
/// camera's vertical field of view in radians, the output height in physical pixels, the render
/// scale, and the mesh's texel density in texels per meter at level 0. Below 100 % render scale
/// it is one level finer per halving of the scale.
pub fn wanted_level(
    distance: f32,
    fov_y: f32,
    output_height: u32,
    render_scale: f32,
    texel_density: f32,
) -> u8 {
    let scale = render_scale.clamp(f32::EPSILON, 1.0);
    let height = (output_height as f32 * scale).floor().max(1.0);
    let pixels_per_meter = height / (2.0 * distance.max(f32::EPSILON) * (fov_y * 0.5).tan());
    let level = (texel_density / pixels_per_meter).log2() - (1.0 / scale).log2();
    // Rounded down: the finer of the two levels the estimate falls between.
    level.floor().clamp(0.0, 15.0) as u8
}

/// A texture's mip levels as the policy sees them.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureInfo {
    /// The width of level 0 in texels, which gives a mesh's texel density.
    pub width: u32,
    /// The bytes of each mip level, finest first.
    pub levels: Vec<u64>,
    /// The finest level in the base part; the levels finer than it are detail parts.
    pub base: u8,
}

impl TextureInfo {
    /// The levels of a `width`×`height` texture with `bits` bits per texel, down to 1×1, with
    /// every level of [`BASE_SIDE`] texels and smaller in the base part.
    pub fn from_size(width: u32, height: u32, bits: u32) -> Self {
        let (mut w, mut h) = (width.max(1), height.max(1));
        let mut levels = Vec::new();
        let mut base = None;
        loop {
            if base.is_none() && w.max(h) <= BASE_SIDE {
                base = u8::try_from(levels.len()).ok();
            }
            levels.push((u64::from(w) * u64::from(h) * u64::from(bits)).div_ceil(8));
            if w == 1 && h == 1 {
                break;
            }
            (w, h) = ((w / 2).max(1), (h / 2).max(1));
        }
        Self {
            width: width.max(1),
            base: base.unwrap_or(0),
            levels,
        }
    }

    /// The bytes of the base part.
    pub fn base_bytes(&self) -> u64 {
        self.levels.iter().skip(usize::from(self.base)).sum()
    }

    fn bytes(&self, level: u8) -> u64 {
        self.levels.get(usize::from(level)).copied().unwrap_or(0)
    }

    /// The detail bytes of the levels from `target` down to the base part.
    pub(crate) fn detail_from(&self, target: u8) -> u64 {
        (target..self.base).map(|l| self.bytes(l)).sum()
    }
}

/// What the GPU side does after a frame's update.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The detail levels to request, in wish-list order: nearest textures first, each coarse to
    /// fine. Levels already requested stay in the list until they arrive.
    pub requests: Vec<(TextureHandle, u8)>,
    /// Detail levels released since the last plan; their memory is no longer counted.
    pub releases: Vec<(TextureHandle, u8)>,
    /// Warnings logged since the last plan.
    pub warnings: Vec<String>,
}

/// Render's residency statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResidencyStats {
    /// The VRAM budget, lowered for the rest of the run by a failed allocation (ENG-REN-042).
    pub vram_budget: u64,
    /// All memory counted: other GPU resources, base parts, and loaded detail levels.
    pub counted: u64,
    /// The texture pool: the budget minus other resources and base parts.
    pub pool: u64,
    /// The bytes of loaded detail levels.
    pub texture_memory: u64,
    /// Textures held coarser than they want because the pool is full.
    pub coarsened: usize,
    /// The bytes of detail levels that have arrived since the start of the run.
    pub arrived_bytes: u64,
}

struct TextureState {
    info: TextureInfo,
    /// Bit `l` is set while detail level `l` is loaded.
    loaded: u32,
    /// When each detail level arrived.
    arrived: Vec<f64>,
    /// The finest level and nearest distance wanted this frame.
    current: Option<(u8, f32)>,
    /// The finest level and nearest distance wanted in each of the last frames.
    window: [Option<(u8, f32)>; WANT_FRAMES],
    last_wanted: f64,
    /// The finest level visible objects want, or the base after [`UNWANTED_AFTER`].
    want: u8,
    nearest: f32,
    /// The wanted level after over-budget coarsening.
    target: u8,
    /// Whether the target was coarser than the wanted level after the last update.
    coarsened: bool,
}

impl TextureState {
    fn is_loaded(&self, level: u8) -> bool {
        self.loaded & (1 << level) != 0
    }

    fn memory(&self) -> u64 {
        (0..self.info.base)
            .filter(|&l| self.is_loaded(l))
            .map(|l| self.info.bytes(l))
            .sum()
    }
}

/// The texture residency policy.
pub struct Residency {
    textures: Slots<TextureKind, TextureState>,
    budget: u64,
    /// The budget a failed allocation lowered it to, for the rest of the run.
    lowered: Option<u64>,
    other: u64,
    base_total: u64,
    memory: u64,
    frame: usize,
    now: f64,
    arrived_bytes: u64,
    pool_empty_warned: bool,
    pending: Plan,
}

impl Residency {
    /// A policy with the given VRAM budget and no textures.
    pub fn new(vram_budget: u64) -> Self {
        Self {
            textures: Slots::new(),
            budget: vram_budget,
            lowered: None,
            other: 0,
            base_total: 0,
            memory: 0,
            frame: 0,
            now: 0.0,
            arrived_bytes: 0,
            pool_empty_warned: false,
            pending: Plan::default(),
        }
    }

    /// Registers a texture whose base part is loaded.
    pub fn add_texture(&mut self, info: TextureInfo) -> TextureHandle {
        self.base_total += info.base_bytes();
        let base = info.base;
        let detail = usize::from(base);
        self.textures.insert(TextureState {
            info,
            loaded: 0,
            arrived: vec![0.0; detail],
            current: None,
            window: [None; WANT_FRAMES],
            last_wanted: f64::NEG_INFINITY,
            want: base,
            nearest: f32::INFINITY,
            target: base,
            coarsened: false,
        })
    }

    /// Forgets a texture whose asset unloaded, with all its levels. False for a stale handle.
    pub fn remove_texture(&mut self, h: TextureHandle) -> bool {
        let Some(t) = self.textures.remove(h) else {
            return false;
        };
        self.base_total -= t.info.base_bytes();
        self.memory -= t.memory();
        true
    }

    /// Sets the VRAM budget, as the texture quality setting does; after a failed allocation,
    /// it stays at most what the failure lowered it to (ENG-REN-042).
    pub fn set_vram_budget(&mut self, bytes: u64) {
        self.budget = self.lowered.map_or(bytes, |l| l.min(bytes));
    }

    /// Sets the memory of every other GPU resource render counts: render targets, meshes,
    /// buffers.
    pub fn set_other_memory(&mut self, bytes: u64) {
        self.other = bytes;
    }

    /// A visible object at `distance` meters wants `level` of the texture this frame.
    pub fn want(&mut self, h: TextureHandle, level: u8, distance: f32) {
        if let Some(t) = self.textures.get_mut(h) {
            let level = level.min(t.info.base);
            t.current = Some(match t.current {
                Some((l, d)) => (l.min(level), d.min(distance)),
                None => (level, distance),
            });
        }
    }

    /// The texture pool in bytes.
    pub fn pool(&self) -> u64 {
        self.budget.saturating_sub(self.other + self.base_total)
    }

    /// The level the texture should have loaded after coarsening, or None for a stale handle.
    pub fn wanted(&self, h: TextureHandle) -> Option<u8> {
        self.textures.get(h).map(|t| t.target)
    }

    /// The finest level the texture can be drawn with: every level from it to the base part
    /// is loaded. None for a stale handle.
    pub fn loaded(&self, h: TextureHandle) -> Option<u8> {
        let t = self.textures.get(h)?;
        let mut level = t.info.base;
        while level > 0 && t.is_loaded(level - 1) {
            level -= 1;
        }
        Some(level)
    }

    /// The residency statistics.
    pub fn stats(&self) -> ResidencyStats {
        ResidencyStats {
            vram_budget: self.budget,
            counted: self.counted(),
            pool: self.pool(),
            texture_memory: self.memory,
            coarsened: self
                .textures
                .iter()
                .filter(|(_, t)| t.target > t.want)
                .count(),
            arrived_bytes: self.arrived_bytes,
        }
    }

    /// The detail bytes the textures want before coarsening.
    #[cfg(test)]
    pub(crate) fn wanted_bytes(&self) -> u64 {
        self.textures
            .iter()
            .map(|(_, t)| t.info.detail_from(t.want))
            .sum()
    }

    fn counted(&self) -> u64 {
        self.other + self.base_total + self.memory
    }

    /// A requested detail level arrived at `now`. False when it no longer fits in the pool,
    /// even after releasing levels no texture wants: the GPU side drops it.
    pub fn arrived(&mut self, h: TextureHandle, level: u8, now: f64) -> bool {
        let Some(t) = self.textures.get(h) else {
            return false;
        };
        if level >= t.info.base || t.is_loaded(level) {
            return false;
        }
        let bytes = t.info.bytes(level);
        let pool = self.pool();
        if self.memory + bytes > pool {
            self.release_excess(pool - bytes.min(pool), Some(now), Some(h));
            if self.memory + bytes > pool {
                return false;
            }
        }
        if let Some(t) = self.textures.get_mut(h) {
            t.loaded |= 1 << level;
            t.arrived[usize::from(level)] = now;
        }
        self.memory += bytes;
        self.arrived_bytes += bytes;
        true
    }

    /// Forgets a detail level that arrived but couldn't be put on the GPU, without listing it
    /// as released. False if it wasn't loaded.
    pub fn forget_level(&mut self, h: TextureHandle, level: u8) -> bool {
        let Some(t) = self.textures.get_mut(h) else {
            return false;
        };
        if level >= t.info.base || !t.is_loaded(level) {
            return false;
        }
        t.loaded &= !(1 << level);
        self.memory -= t.info.bytes(level);
        true
    }

    /// A GPU allocation for a detail level failed: the VRAM budget drops to the memory counted
    /// now, for the rest of the run (ENG-REN-042).
    pub fn allocation_failed(&mut self) {
        self.budget = self.counted();
        self.lowered = Some(self.budget);
        let message = format!(
            "a texture allocation failed; the VRAM budget is lowered to {} MiB",
            self.budget / MIB
        );
        log::warn!("{message}");
        self.pending.warnings.push(message);
    }

    /// Updates wanted levels and coarsening at `now`, in seconds, after the frame's wants, and
    /// returns what to request and release.
    pub fn update(&mut self, now: f64) -> Plan {
        self.now = now;
        self.frame = (self.frame + 1) % WANT_FRAMES;
        let slot = self.frame;
        for (_, t) in self.textures.iter_mut() {
            t.window[slot] = t.current.take();
            if t.window[slot].is_some() {
                t.last_wanted = now;
            }
            let recent = t
                .window
                .iter()
                .flatten()
                .fold(None, |acc, &(l, d)| match acc {
                    None => Some((l, d)),
                    Some((al, ad)) => Some((l.min(al), d.min(ad))),
                });
            match recent {
                Some((l, d)) => (t.want, t.nearest) = (l, d),
                None if now - t.last_wanted >= UNWANTED_AFTER => {
                    (t.want, t.nearest) = (t.info.base, f32::INFINITY);
                }
                None => {}
            }
        }

        let pool = self.pool();
        if pool == 0 && self.base_total > 0 && !self.pool_empty_warned {
            self.pool_empty_warned = true;
            warn::log_always(
                &mut self.pending.warnings,
                "the base parts of all textures don't fit in the VRAM budget; the texture pool \
                 is empty"
                    .to_owned(),
            );
        }
        self.coarsen(pool);
        if self.memory > pool {
            self.release_excess(pool, None, None);
        }
        let mut plan = std::mem::take(&mut self.pending);
        plan.requests = self.requests(pool);
        plan.releases.append(&mut self.pending.releases);
        plan.warnings.append(&mut self.pending.warnings);
        plan
    }

    /// Fits the targets into the pool by coarsening in rounds, farthest first. A coarsened
    /// texture only refines as far as it would with the pool [`REFINE_MARGIN`] smaller, so
    /// coarsening is undone only once the pool has room for the finer level and the margin.
    fn coarsen(&mut self, pool: u64) {
        let mut order: Vec<(f32, u32, TextureHandle)> = self
            .textures
            .iter()
            .map(|(h, t)| (t.nearest, h.index(), h))
            .collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let infos: Vec<(&TextureInfo, u8)> = order
            .iter()
            .filter_map(|&(_, _, h)| self.textures.get(h).map(|t| (&t.info, t.want)))
            .collect();
        let fit = rounds(&infos, pool);
        let margin = (pool as f64 * REFINE_MARGIN) as u64;
        let fit_tight = rounds(&infos, pool.saturating_sub(margin));
        for (i, &(_, _, h)) in order.iter().enumerate() {
            let Some(t) = self.textures.get_mut(h) else {
                continue;
            };
            let (a, b) = (fit[i], fit_tight[i]);
            t.target = if t.coarsened && a < t.target {
                a.max(t.target.min(b))
            } else {
                a
            };
            t.coarsened = t.target > t.want;
        }
    }

    /// Loaded levels finer than their texture's target in release order: the textures that
    /// went longest without wanting them first, each finest first. With `now`, levels younger
    /// than [`MIN_STAY`] are left out; `keep` is never released from.
    fn releasable(
        &self,
        now: Option<f64>,
        keep: Option<TextureHandle>,
    ) -> Vec<(TextureHandle, u8)> {
        let mut order: Vec<(f64, u32, TextureHandle)> = self
            .textures
            .iter()
            .filter(|&(h, t)| Some(h) != keep && (0..t.target).any(|l| t.is_loaded(l)))
            .map(|(h, t)| (t.last_wanted, h.index(), h))
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut out = Vec::new();
        for (_, _, h) in order {
            let Some(t) = self.textures.get(h) else {
                continue;
            };
            for level in 0..t.target {
                let young = now.is_some_and(|n| n - t.arrived[usize::from(level)] < MIN_STAY);
                if t.is_loaded(level) && !young {
                    out.push((h, level));
                }
            }
        }
        out
    }

    fn release(&mut self, h: TextureHandle, level: u8) {
        if let Some(t) = self.textures.get_mut(h) {
            t.loaded &= !(1 << level);
            self.memory -= t.info.bytes(level);
            self.pending.releases.push((h, level));
        }
    }

    /// Releases levels in [`Self::releasable`] order until texture memory is at most `limit`.
    fn release_excess(&mut self, limit: u64, now: Option<f64>, keep: Option<TextureHandle>) {
        for (h, level) in self.releasable(now, keep) {
            if self.memory <= limit {
                return;
            }
            self.release(h, level);
        }
    }

    /// The wish list: levels between each texture's target and its base part that aren't
    /// loaded, nearest textures first, as far as they fit in the pool after releasing levels
    /// no texture wants.
    fn requests(&mut self, pool: u64) -> Vec<(TextureHandle, u8)> {
        let mut order: Vec<(f32, u32, TextureHandle)> = self
            .textures
            .iter()
            .filter(|(_, t)| (t.target..t.info.base).any(|l| !t.is_loaded(l)))
            .map(|(h, t)| (t.nearest, h.index(), h))
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let releasable = self.releasable(Some(self.now), None);
        let mut next_release = releasable.into_iter();
        let mut out = Vec::new();
        let mut projected = self.memory;
        for (_, _, h) in order {
            let Some(t) = self.textures.get(h) else {
                continue;
            };
            let missing: Vec<(u8, u64)> = (t.target..t.info.base)
                .rev()
                .filter(|&l| !t.is_loaded(l))
                .map(|l| (l, t.info.bytes(l)))
                .collect();
            for (level, bytes) in missing {
                while projected + bytes > pool {
                    let Some((rh, rl)) = next_release.next() else {
                        break;
                    };
                    let before = self.memory;
                    self.release(rh, rl);
                    projected -= before - self.memory;
                }
                if projected + bytes > pool {
                    break;
                }
                projected += bytes;
                out.push((h, level));
            }
        }
        out
    }
}

/// The targets that fit `wanted` levels into `pool`: rounds go down the list, which is
/// sorted farthest first, and coarsen each texture by one level until the levels fit.
fn rounds(wanted: &[(&TextureInfo, u8)], pool: u64) -> Vec<u8> {
    let mut targets: Vec<u8> = wanted.iter().map(|&(_, w)| w).collect();
    let mut need: u64 = wanted.iter().map(|&(info, w)| info.detail_from(w)).sum();
    while need > pool {
        let mut coarsened = false;
        for (target, &(info, _)) in targets.iter_mut().zip(wanted) {
            if *target < info.base {
                need -= info.bytes(*target);
                *target += 1;
                coarsened = true;
                if need <= pool {
                    break;
                }
            }
        }
        if !coarsened {
            break;
        }
    }
    targets
}

#[cfg(test)]
mod tests;
