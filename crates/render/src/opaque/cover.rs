//! Ground cover's draws in the prepass and opaque shading (ENG-TER, Ground cover): each
//! primitive of each kind's mesh, at its finest level, draws the kind's instances of the
//! frame's scatter with one indirect draw (see `crate::terrain`'s `cover`). Its material's
//! ground cover pipelines share the material's fragment shaders; their vertex shader places
//! each instance where the scatter put it and sways it by the mesh's sway weights, as
//! vegetation (`shaders/opaque.wgsl`). Ground cover casts no shadows, so the shadow maps don't
//! draw it, and a primitive whose material blends draws nothing, since ground cover draws in
//! neither the transparent pass nor the shadow maps. Its draws are timed as their own share of
//! opaque shading, in both passes (ENG-TER, Budget).

use mudwright_core::math::{Affine3A, Mat4};

use super::{DRAW_BYTES, OpaquePass, Stage, push, push_material};
use crate::gpu::Gpu;
use crate::scene::Scene;
use crate::terrain::CoverDraw;
use crate::timing::{GpuPass, GpuTimer, TerrainShare};

impl OpaquePass {
    /// Appends the frame's ground cover draw data to the draw buffer's bytes `draws` and hands
    /// the draws to the scatter: one per primitive of each kind's uploaded mesh.
    pub(super) fn gather_cover(&mut self, gpu: &mut Gpu, scene: &Scene, draws: &mut Vec<u8>) {
        self.cover.clear();
        let mut list = Vec::new();
        let kinds = self.terrain.cover_kinds();
        for (kind, c) in (0u32..).zip(scene.terrain_cover.iter().take(kinds)) {
            let Some(c) = c else { continue };
            let Some(mesh) = self.meshes.get(&c.mesh) else {
                continue;
            };
            let parts = u16::try_from(mesh.primitives.len()).unwrap_or(u16::MAX);
            for part in 0..parts {
                let what = (c.mesh, &*c.materials, Affine3A::IDENTITY);
                let Some((r, blended)) = self.resolve_mesh(scene, what, part, 0) else {
                    continue;
                };
                if blended {
                    continue;
                }
                let index = u32::try_from(draws.len() as u64 / DRAW_BYTES).unwrap_or(u32::MAX);
                let node = Mat4::from(r.node);
                let normal = Mat4::from_mat3a(r.node.matrix3.inverse().transpose());
                for m in [node, node, normal] {
                    push(draws, &m.to_cols_array());
                }
                push_material(draws, r.material, r.cutoff, false);
                let range = r.recorded.range;
                list.push(CoverDraw {
                    kind,
                    draw: index,
                    first_index: range.first_index,
                    indices: range.indices,
                    base_vertex: range.base_vertex,
                });
                self.cover.push(r.recorded);
            }
        }
        self.terrain.set_cover_draws(gpu, &list);
    }

    /// Draws the frame's ground cover in a main-view pass at `stage`, timed as its own share of
    /// opaque shading, after binding the opaque frame bind group `bind_group`.
    pub(super) fn draw_cover(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        bind_group: &wgpu::BindGroup,
        stage: Stage,
        timer: &mut GpuTimer,
    ) {
        if self.cover.is_empty() {
            return;
        }
        timer.mark_share(pass, GpuPass::OpaqueShading, Some(TerrainShare::Cover));
        pass.set_bind_group(0, bind_group, &[]);
        let mut current: Option<(u16, crate::maps::TextureSet)> = None;
        let mut bound = None;
        for (n, r) in self.cover.iter().enumerate() {
            let pipelines = match r.pipelines.checked_sub(1) {
                None => Some(&self.standard),
                Some(i) => self.custom.get(usize::from(i)).map(|c| &c.pipelines),
            };
            let (Some(p), Some(group)) = (pipelines, self.maps.group(&r.textures)) else {
                continue;
            };
            if current != Some((r.pipelines, r.textures)) {
                pass.set_pipeline(match stage {
                    Stage::Prepass => &p.cover_prepass,
                    Stage::Shade => &p.cover_shade,
                });
                pass.set_bind_group(1, group, &[]);
                current = Some((r.pipelines, r.textures));
            }
            if self.bind_mesh(pass, r, &mut bound) {
                self.terrain.draw_cover(pass, n);
            }
        }
    }
}
