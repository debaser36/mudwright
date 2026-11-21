//! Texture streaming (ENG-REN, Texture residency and VRAM; ADR-0007): the GPU side of the
//! residency policy. It hands the policy's requests to the assets crate as a wish list, puts
//! each detail part that arrives on the GPU with the levels the texture already has, and gives
//! released parts back to the assets crate.
//!
//! A texture's GPU copy holds the levels from the finest loaded one down to 1×1, so a level
//! that arrives or goes replaces the copy, and the old one is freed after its frames. Until
//! then render still counts it, so the stream keeps room in the VRAM budget for old copies and
//! puts a new copy on the GPU only once render's count has room for it (ENG-REN-017). A failed
//! allocation for that copy lowers the VRAM budget (ENG-REN-042); it is not a GPU failure.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use mudwright_assets::{AssetId, Assets, Priority, WishListId};

use crate::gpu::Gpu;
use crate::passes::Passes;
use crate::residency::{Residency, ResidencyStats, TextureHandle, TextureInfo};
use crate::scene::Scene;
use crate::texture::{TextureData, TextureLevel, detail_part};

/// Where the stream puts textures with their detail levels: the GPU, or a test's stand-in.
pub trait TextureUploads {
    /// Uploads texture `h` with `details`, its loaded detail levels from the finest down to the
    /// base part, replacing its earlier upload. False, with the earlier upload kept, when the
    /// allocation failed.
    fn upload(&mut self, h: TextureHandle, data: &TextureData, details: &[&TextureLevel]) -> bool;
    /// The memory of every other GPU resource render counts: everything but the textures
    /// uploaded, and those released and not yet destroyed.
    fn other_memory(&self) -> u64;
    /// The memory of the textures released and not yet destroyed, which render still counts
    /// until their frames have finished. A stand-in without frames has none.
    fn in_flight(&self) -> u64 {
        0
    }
}

/// The GPU as the stream's upload target: the material textures of the render passes.
pub struct GpuUploads<'a> {
    /// The device.
    pub gpu: &'a mut Gpu,
    /// The passes that draw the textures.
    pub passes: &'a mut Passes,
}

impl TextureUploads for GpuUploads<'_> {
    fn upload(&mut self, h: TextureHandle, data: &TextureData, details: &[&TextureLevel]) -> bool {
        self.passes
            .upload_texture_detail(self.gpu, h, data, details)
    }

    fn other_memory(&self) -> u64 {
        self.gpu
            .memory()
            .total()
            .saturating_sub(self.passes.texture_bytes() + self.gpu.released_texture_bytes())
    }

    fn in_flight(&self) -> u64 {
        self.gpu.released_texture_bytes()
    }
}

struct Streamed {
    /// The texture in the residency policy.
    policy: TextureHandle,
    asset: AssetId,
    data: Arc<TextureData>,
    /// Its levels' sizes.
    info: TextureInfo,
    /// The detail levels loaded, by level.
    levels: Vec<Option<Arc<TextureLevel>>>,
    /// The finest level of the GPU copy.
    uploaded: u8,
}

impl Streamed {
    /// The finest level from which every level down to the base part is loaded.
    fn complete(&self) -> u8 {
        let mut level = self.data.base;
        while level > 0 && self.levels[usize::from(level - 1)].is_some() {
            level -= 1;
        }
        level
    }

    /// The bytes of its GPU copy with levels from `finest` down.
    fn copy_bytes(&self, finest: u8) -> u64 {
        self.info.base_bytes() + self.info.detail_from(finest)
    }
}

/// The texture stream: render's textures with their detail levels, and the policy that picks
/// them.
pub struct TextureStream {
    residency: Residency,
    list: Option<WishListId>,
    textures: HashMap<TextureHandle, Streamed>,
    /// The scene's texture of each policy texture.
    scene: HashMap<TextureHandle, TextureHandle>,
    /// Detail levels wished for that haven't arrived, as (scene texture, level).
    wished: BTreeSet<(TextureHandle, u8)>,
    /// Textures whose loaded levels differ from their GPU copy, waiting for room.
    pending: BTreeSet<TextureHandle>,
    warnings: Vec<String>,
}

impl TextureStream {
    /// A stream with the given VRAM budget and no textures.
    pub fn new(vram_budget: u64) -> Self {
        Self {
            residency: Residency::new(vram_budget),
            list: None,
            textures: HashMap::new(),
            scene: HashMap::new(),
            wished: BTreeSet::new(),
            pending: BTreeSet::new(),
            warnings: Vec::new(),
        }
    }

    /// Streams the scene's texture `h`, whose base part `data` of asset `asset` is uploaded,
    /// replacing an earlier version under the same handle.
    pub fn track(
        &mut self,
        assets: &mut Assets,
        h: TextureHandle,
        asset: AssetId,
        data: Arc<TextureData>,
    ) {
        self.untrack(assets, h);
        let info = data.info();
        let policy = self.residency.add_texture(info.clone());
        self.scene.insert(policy, h);
        self.textures.insert(
            h,
            Streamed {
                policy,
                asset,
                levels: vec![None; usize::from(data.base)],
                uploaded: data.base,
                info,
                data,
            },
        );
    }

    /// Stops streaming a texture, giving its detail parts back to the assets crate; its GPU
    /// copy goes with [`crate::Passes::remove_texture`].
    pub fn untrack(&mut self, assets: &mut Assets, h: TextureHandle) {
        let Some(s) = self.textures.remove(&h) else {
            return;
        };
        self.residency.remove_texture(s.policy);
        self.scene.remove(&s.policy);
        self.wished.retain(|&(t, _)| t != h);
        self.pending.remove(&h);
        for level in 0..s.data.base {
            if let Some(part) = detail_part(s.data.base, level) {
                assets.release_detail(s.asset, part);
            }
        }
    }

    /// A visible object at `distance` meters wants `level` of the scene's texture `h` this
    /// frame.
    pub fn want(&mut self, h: TextureHandle, level: u8, distance: f32) {
        if let Some(s) = self.textures.get(&h) {
            self.residency.want(s.policy, level, distance);
        }
    }

    /// Takes the wanted levels the scene's visible objects estimated
    /// ([`Scene::estimate_wants`]) as this frame's wants.
    pub fn take_wants(&mut self, scene: &mut Scene) {
        for w in scene.take_wants() {
            self.want(w.texture, w.level, w.distance);
        }
    }

    /// The level the scene's texture `h` should have loaded, after over-budget coarsening, or
    /// `None` if it isn't streamed.
    pub fn wanted(&self, h: TextureHandle) -> Option<u8> {
        self.textures
            .get(&h)
            .and_then(|s| self.residency.wanted(s.policy))
    }

    /// Sets the VRAM budget, as the texture quality setting does.
    pub fn set_vram_budget(&mut self, bytes: u64) {
        self.residency.set_vram_budget(bytes);
    }

    /// The residency statistics, with the VRAM budget.
    pub fn stats(&self) -> ResidencyStats {
        self.residency.stats()
    }

    /// The finest level of the scene's texture `h` on the GPU, or `None` if it isn't streamed.
    pub fn uploaded(&self, h: TextureHandle) -> Option<u8> {
        self.textures.get(&h).map(|s| s.uploaded)
    }

    /// Takes the warnings logged since the last call.
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    /// Runs the policy at `now`, in seconds, after the frame's wants: gives released parts
    /// back, wishes for the requested ones, and uploads the textures whose levels changed as
    /// far as render's count has room. The room kept for old copies counts as other memory.
    pub fn update(&mut self, now: f64, assets: &mut Assets, uploads: &mut impl TextureUploads) {
        let room = self.copy_room();
        self.residency
            .set_other_memory(uploads.other_memory() + room);
        let plan = self.residency.update(now);
        self.warnings.extend(plan.warnings);
        let mut changed = BTreeSet::new();
        for (p, level) in plan.releases {
            let Some(&h) = self.scene.get(&p) else {
                continue;
            };
            if let Some(s) = self.textures.get_mut(&h) {
                s.levels[usize::from(level)] = None;
                if let Some(part) = detail_part(s.data.base, level) {
                    assets.release_detail(s.asset, part);
                }
                changed.insert(h);
            }
        }
        let mut wishes = Vec::with_capacity(plan.requests.len());
        for (p, level) in plan.requests {
            let Some(&h) = self.scene.get(&p) else {
                continue;
            };
            if let Some(s) = self.textures.get(&h)
                && let Some(part) = detail_part(s.data.base, level)
            {
                wishes.push((s.asset, part));
                self.wished.insert((h, level));
            }
        }
        let list = *self
            .list
            .get_or_insert_with(|| assets.wish_list(Priority::Background));
        assets.set_wishes(list, wishes);
        self.take_arrivals(now, assets, &mut changed);
        self.pending.append(&mut changed);
        self.upload_pending(assets, uploads, room);
    }

    /// The room kept in the VRAM budget for old GPU copies waiting for their frames: the
    /// largest texture's full copy, so any texture can be replaced once the others are freed.
    fn copy_room(&self) -> u64 {
        self.textures
            .values()
            .map(|s| s.copy_bytes(0))
            .max()
            .unwrap_or(0)
    }

    /// Puts the textures whose levels changed on the GPU, keeping render's count within the
    /// VRAM budget: a texture's old copy stays counted until its frames have finished, so a
    /// new copy goes only once the old one fits in `room` beside the old copies still counted,
    /// and one that gains levels only once they fit in the pool beside the levels the GPU
    /// holds. Textures that lose levels go first, freeing pool memory; the rest wait for a
    /// later frame and draw their old copies until then.
    fn upload_pending(
        &mut self,
        assets: &mut Assets,
        uploads: &mut impl TextureUploads,
        room: u64,
    ) {
        let pool = self.residency.pool();
        let mut on_gpu: u64 = self
            .textures
            .values()
            .map(|s| s.info.detail_from(s.uploaded))
            .sum();
        let mut order: Vec<(bool, TextureHandle)> = self
            .pending
            .iter()
            .filter_map(|&h| {
                let s = self.textures.get(&h)?;
                Some((s.complete() < s.uploaded, h))
            })
            .collect();
        order.sort_unstable();
        for (gains, h) in order {
            let Some(s) = self.textures.get(&h) else {
                continue;
            };
            let finest = s.complete();
            if finest == s.uploaded {
                self.pending.remove(&h);
                continue;
            }
            if uploads.in_flight() + s.copy_bytes(s.uploaded) > room {
                break;
            }
            let after = on_gpu - s.info.detail_from(s.uploaded) + s.info.detail_from(finest);
            if gains && after > pool {
                continue;
            }
            self.pending.remove(&h);
            if !self.upload(h, assets, uploads) {
                // A failed allocation lowered the budget; the next frame plans with it.
                break;
            }
            on_gpu = after;
        }
    }

    /// Hands the wished levels that have loaded to the policy; those it can't fit go back.
    fn take_arrivals(
        &mut self,
        now: f64,
        assets: &mut Assets,
        changed: &mut BTreeSet<TextureHandle>,
    ) {
        let wished: Vec<_> = self.wished.iter().copied().collect();
        for (h, level) in wished {
            let Some(s) = self.textures.get_mut(&h) else {
                self.wished.remove(&(h, level));
                continue;
            };
            let Some(part) = detail_part(s.data.base, level) else {
                self.wished.remove(&(h, level));
                continue;
            };
            let Some(value) = assets.detail(s.asset, part) else {
                continue;
            };
            self.wished.remove(&(h, level));
            let fits = value.downcast::<TextureLevel>().ok().filter(|l| {
                l.level == level
                    && l.format == s.data.format
                    && (l.width, l.height) == s.data.level_size(level)
            });
            match fits {
                Some(l) if self.residency.arrived(s.policy, level, now) => {
                    s.levels[usize::from(level)] = Some(l);
                    changed.insert(h);
                }
                _ => assets.release_detail(s.asset, part),
            }
        }
    }

    /// Puts a texture's complete levels on the GPU; false if nothing changed on it. A failed
    /// allocation forgets the levels that aren't on the GPU and lowers the VRAM budget
    /// (ENG-REN-042).
    fn upload(
        &mut self,
        h: TextureHandle,
        assets: &mut Assets,
        uploads: &mut impl TextureUploads,
    ) -> bool {
        let Some(s) = self.textures.get_mut(&h) else {
            return false;
        };
        let finest = s.complete();
        if finest == s.uploaded {
            return false;
        }
        let details: Vec<&TextureLevel> = s.levels[usize::from(finest)..]
            .iter()
            .flatten()
            .map(|l| l.as_ref())
            .collect();
        if uploads.upload(h, &s.data, &details) {
            s.uploaded = finest;
            return true;
        }
        for level in 0..s.uploaded {
            if s.levels[usize::from(level)].take().is_some() {
                self.residency.forget_level(s.policy, level);
                if let Some(part) = detail_part(s.data.base, level) {
                    assets.release_detail(s.asset, part);
                }
            }
        }
        // The policy logs the warning, and lists it in its next plan.
        self.residency.allocation_failed();
        false
    }
}

#[cfg(test)]
mod tests;
