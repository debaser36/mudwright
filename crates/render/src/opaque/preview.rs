//! Preview views (ENG-REN, Cameras and views; ENG-REN-011): up to 4 small offscreen views,
//! each drawn only in a frame whose 2D draw lists show it, into a texture of the size it asks
//! for, whatever the render scale.
//!
//! A preview draws its instances with the standard material's shading, custom materials by
//! their standard factors, under its own light setup: one directional light, and an ambient
//! term that also lights reflections as a uniform environment (`preview_shade` in
//! `shaders/opaque.wgsl`). Nothing of the world reaches it: no local lights, shadows, decals,
//! sky, interior volumes, wetness, or fog. Shading tone-maps each pixel at exposure 1 and
//! encodes it in sRGB, its only post effect, into a premultiplied texture that is transparent
//! where no instance covers it. Opaque and masked primitives draw first, and blended ones over
//! them, farthest first.
//!
//! Each preview index has a slot: its texture and depth, made at the preview's size and made
//! again when that changes, and its own frame and draw buffers, since a frame records all its
//! previews before it is submitted. A slot whose preview a frame drawn with the world doesn't
//! draw is freed. Instances draw at their finest level, and skinned meshes in their bind pose,
//! since a preview instance carries no poses.

use std::collections::HashMap;

use mudwright_core::math::Mat4;

use super::{
    DEPTH_FORMAT, DRAW_BYTES, FRAME_BYTES, LIGHT_BYTES, OpaquePass, Recorded, Resolved, Shared,
    buffer, push, push_material, push_u32, render_pipeline, view_matrix, view_proj,
};
use crate::frame::{MAX_PREVIEW_VIEWS, PreviewView};
use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::maps::TextureSet;
use crate::passes::create_2d;
use crate::scene::Scene;

/// A preview texture's format: premultiplied, sRGB-encoded values, as 2D draw lists sample.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// A slot's first draw buffer capacity, in draws; it doubles when a preview needs more.
const FIRST_DRAWS: u64 = 64;

/// One preview index's targets and buffers.
struct Slot {
    size: [u32; 2],
    color: GpuTexture,
    view: wgpu::TextureView,
    depth: GpuTexture,
    depth_view: wgpu::TextureView,
    frame: GpuBuffer,
    draws: GpuBuffer,
    /// The draws of its last frame, in the draw buffer's order.
    recorded: Vec<Recorded>,
}

impl Slot {
    fn new(gpu: &mut Gpu, size: [u32; 2]) -> Self {
        let extent = (size[0], size[1]);
        let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let color = create_2d(
            gpu,
            "preview",
            extent,
            FORMAT,
            attachment | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = create_2d(gpu, "preview depth", extent, DEPTH_FORMAT, attachment);
        let view = color
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let uniform = wgpu::BufferUsages::UNIFORM;
        let storage = wgpu::BufferUsages::STORAGE;
        Self {
            size,
            color,
            view,
            depth,
            depth_view,
            frame: buffer(gpu, "preview frame", FRAME_BYTES, uniform),
            draws: buffer(gpu, "preview draws", FIRST_DRAWS * DRAW_BYTES, storage),
            recorded: Vec::new(),
        }
    }

    fn release(self, gpu: &mut Gpu) {
        gpu.release_texture(self.color);
        gpu.release_texture(self.depth);
        gpu.release_buffer(self.frame);
        gpu.release_buffer(self.draws);
    }
}

/// The preview pipeline and the slots of the preview indices.
pub(crate) struct Previews {
    pipeline: wgpu::RenderPipeline,
    /// The empty local light list that every preview binds.
    lights: GpuBuffer,
    slots: [Option<Slot>; MAX_PREVIEW_VIEWS],
    /// The slots drawn in the frame being recorded.
    drawn: [bool; MAX_PREVIEW_VIEWS],
}

impl Previews {
    /// Creates the pipeline, which draws with `module`'s `preview_shade` in the opaque passes'
    /// `layout`.
    pub(crate) fn new(
        gpu: &mut Gpu,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
    ) -> Self {
        let pipeline = render_pipeline(
            gpu.device(),
            layout,
            module,
            ("preview", "preview_shade"),
            &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            (Some(true), wgpu::FrontFace::Ccw),
        );
        let lights = buffer(
            gpu,
            "preview lights",
            LIGHT_BYTES,
            wgpu::BufferUsages::STORAGE,
        );
        Self {
            pipeline,
            lights,
            slots: [const { None }; MAX_PREVIEW_VIEWS],
            drawn: [false; MAX_PREVIEW_VIEWS],
        }
    }

    /// The slot of preview `index` at `size`, made or made again as needed.
    fn slot(&mut self, gpu: &mut Gpu, index: usize, size: [u32; 2]) -> &mut Slot {
        let slot = &mut self.slots[index];
        if slot.as_ref().is_some_and(|s| s.size != size)
            && let Some(old) = slot.take()
        {
            old.release(gpu);
        }
        slot.get_or_insert_with(|| Slot::new(gpu, size))
    }
}

impl OpaquePass {
    /// Starts a frame's preview views: none is drawn until [`OpaquePass::record_previews`].
    pub(crate) fn clear_previews(&mut self) {
        self.previews.drawn = [false; MAX_PREVIEW_VIEWS];
    }

    /// Draws the frame's preview views whose index `shown` marks, and frees the slots of the
    /// others.
    pub(crate) fn record_previews(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        previews: &[PreviewView],
        shown: [bool; MAX_PREVIEW_VIEWS],
        shared: &Shared<'_>,
    ) {
        self.clear_previews();
        for (index, shown) in shown.into_iter().enumerate() {
            match previews.get(index) {
                Some(view) if shown && !view.size.contains(&0) => {
                    self.record_preview(gpu, encoder, scene, index, view, shared);
                    self.previews.drawn[index] = true;
                }
                _ => {
                    if let Some(old) = self.previews.slots[index].take() {
                        old.release(gpu);
                    }
                }
            }
        }
    }

    /// The textures of the preview views drawn in the frame being recorded, by index.
    pub(crate) fn preview_views(&self) -> [Option<&wgpu::TextureView>; MAX_PREVIEW_VIEWS] {
        let p = &self.previews;
        std::array::from_fn(|i| p.slots[i].as_ref().filter(|_| p.drawn[i]).map(|s| &s.view))
    }

    /// The preview views drawn in the frame being recorded.
    pub(crate) fn previews_drawn(&self) -> usize {
        self.previews.drawn.iter().filter(|&&d| d).count()
    }

    /// The texture of preview `index`, while its slot exists.
    #[cfg(test)]
    pub(crate) fn preview_texture(&self, index: usize) -> Option<&wgpu::Texture> {
        Some(&self.previews.slots.get(index)?.as_ref()?.color.texture)
    }

    fn record_preview(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        index: usize,
        view: &PreviewView,
        shared: &Shared<'_>,
    ) {
        let mut opaque = Vec::new();
        let mut blended = Vec::new();
        for instance in &view.instances {
            let parts = self
                .meshes
                .get(&instance.mesh)
                .map_or(0, |m| m.primitives.len());
            for part in (0..parts).filter_map(|p| u16::try_from(p).ok()) {
                let what = (instance.mesh, &*instance.materials, instance.transform);
                match self.resolve_mesh(scene, what, part, 0) {
                    Some((r, true)) => blended.push(r),
                    Some((r, false)) => opaque.push(r),
                    None => {}
                }
            }
        }
        let mut sets: HashMap<TextureSet, usize> = HashMap::new();
        opaque.sort_by_cached_key(|r| {
            let n = sets.len();
            *sets.entry(r.recorded.textures).or_insert(n)
        });
        let eye = view.camera.position;
        let distance = |r: &Resolved<'_>| (r.transform * r.node).translation.distance(eye.into());
        blended.sort_by(|a, b| distance(b).total_cmp(&distance(a)));

        let mut draws = Vec::new();
        let mut recorded = Vec::with_capacity(opaque.len() + blended.len());
        let all = opaque.iter().map(|r| (r, false));
        for (r, transparent) in all.chain(blended.iter().map(|r| (r, true))) {
            let model = r.transform * r.node;
            let normal = Mat4::from_mat3a(model.matrix3.inverse().transpose());
            for m in [Mat4::from(model), Mat4::from(model), normal] {
                push(&mut draws, &m.to_cols_array());
            }
            push_material(&mut draws, r.material, r.cutoff, transparent);
            recorded.push(r.recorded);
        }
        for r in &recorded {
            self.maps.prepare(gpu.device(), &r.textures);
        }

        let slot = self.previews.slot(gpu, index, view.size);
        let needed = (draws.len() as u64).max(DRAW_BYTES);
        if slot.draws.buffer.size() < needed {
            let storage = wgpu::BufferUsages::STORAGE;
            let grown = buffer(gpu, "preview draws", needed.next_power_of_two(), storage);
            gpu.release_buffer(std::mem::replace(&mut slot.draws, grown));
        }
        if !draws.is_empty() {
            gpu.queue().write_buffer(&slot.draws.buffer, 0, &draws);
        }
        gpu.queue()
            .write_buffer(&slot.frame.buffer, 0, &preview_frame(view));
        slot.recorded = recorded;

        let Some(slot) = self.previews.slots[index].as_ref() else {
            return;
        };
        let own = [&slot.frame, &slot.draws, &self.previews.lights].map(|b| &b.buffer);
        let bind_group = self.bind_group(gpu, "preview", own, shared);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("preview"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &slot.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &slot.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.previews.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        let mut first = 0;
        for set in slot.recorded.chunk_by(|a, b| a.textures == b.textures) {
            if let Some(group) = self.maps.group(&set[0].textures) {
                pass.set_bind_group(1, group, &[]);
                self.draw_list(&mut pass, set, first);
            }
            first += u32::try_from(set.len()).unwrap_or(u32::MAX);
        }
    }
}

/// The frame uniform of a preview: its camera at its aspect ratio, and its light setup as the
/// directional light and sky ambient, with no local lights.
fn preview_frame(view: &PreviewView) -> Vec<u8> {
    let [w, h] = view.size.map(|s| s as f32);
    let camera = &view.camera;
    let view_proj = view_proj(camera, w / h);
    let mut bytes = Vec::with_capacity(FRAME_BYTES as usize);
    for m in [view_proj, view_proj, view_matrix(camera)] {
        push(&mut bytes, &m.to_cols_array());
    }
    let light = &view.light;
    push(&mut bytes, &camera.position.extend(1.0).to_array());
    let toward = (-light.direction).normalize_or_zero();
    push(&mut bytes, &toward.extend(0.0).to_array());
    push(&mut bytes, &light.color.extend(0.0).to_array());
    push(&mut bytes, &light.ambient.extend(0.0).to_array());
    push(&mut bytes, &[camera.near, camera.far, w, h]);
    // No local lights, and no wetness.
    push_u32(&mut bytes, &[0, 1, 0, 0]);
    // No wind, no previous wind, no jitter, no fog.
    push(&mut bytes, &[0.0; 16]);
    bytes
}
