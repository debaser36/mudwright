//! Wanted mip levels (ENG-REN, Texture residency and VRAM): each frame, a share of the visible
//! objects estimates, for each texture it uses, the finest mip level that would be visible.
//! The scene keeps the estimates until the texture stream takes them
//! ([`crate::TextureStream::take_wants`]).

use mudwright_core::math::{Affine3A, Vec3};

use crate::material::MaterialHandle;
use crate::prepare::{Prepared, world_sphere};
use crate::residency::{TextureHandle, WANT_FRAMES, wanted_level};
use crate::scene::{MeshHandle, Scene};
use crate::settings::{GraphicsSettings, MAX_RENDER_SCALE, MIN_RENDER_SCALE};
use crate::view::Camera;

/// A texture that visible objects want.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureWant {
    /// The scene's texture.
    pub texture: TextureHandle,
    /// The finest mip level any of them wants.
    pub level: u8,
    /// The distance in meters of the nearest of them.
    pub distance: f32,
}

/// The view an object is seen in.
struct WantView {
    eye: Vec3,
    fov_y: f32,
    near: f32,
    /// The output's height in physical pixels.
    height: u32,
    /// The render scale as a fraction.
    scale: f32,
}

impl WantView {
    fn new(camera: &Camera, height: u32, scale: f32) -> Self {
        Self {
            eye: camera.position,
            fov_y: camera.fov_y,
            near: camera.near.max(f32::EPSILON),
            height,
            scale,
        }
    }
}

/// One object seen in a view.
struct Seen<'a> {
    mesh: MeshHandle,
    transform: &'a Affine3A,
    materials: &'a [MaterialHandle],
}

impl Scene {
    /// Estimates the wanted levels of this frame's share of the visible objects: the instances
    /// the main view of `prepared` draws, for an output `output_height` physical pixels high at
    /// the render scale of `settings`, and the objects of its preview views. Each object
    /// estimates in one frame of [`WANT_FRAMES`], in rotation, so a newly visible object's
    /// wanted levels are known within that many frames. An object's distance is that of the
    /// nearest point of its bounds. The region's own cloud and star textures, and the weather's
    /// color grading tables, want their finest level in every frame.
    pub fn estimate_wants(
        &mut self,
        prepared: &Prepared,
        output_height: u32,
        settings: &GraphicsSettings,
    ) {
        self.want_turn = (self.want_turn + 1) % WANT_FRAMES;
        let turn = self.want_turn;
        let percent = settings
            .render_scale
            .clamp(MIN_RENDER_SCALE, MAX_RENDER_SCALE);
        let main = WantView::new(&self.camera, output_height, f32::from(percent) / 100.0);
        let mut found = Vec::new();
        // An instance's draws are adjacent, one per primitive drawn.
        let mut draws = prepared.main.iter().peekable();
        while let Some(first) = draws.next() {
            let mut parts = vec![first.part];
            while let Some(d) = draws.next_if(|d| d.instance == first.instance) {
                parts.push(d.part);
            }
            if first.instance.index() as usize % WANT_FRAMES != turn {
                continue;
            }
            if let Some(state) = self.instances.get(first.instance) {
                let seen = Seen {
                    mesh: state.desc.mesh,
                    transform: &state.desc.transform,
                    materials: &state.desc.materials,
                };
                self.estimate(&main, &seen, &parts, &mut found);
            }
        }
        for view in &prepared.previews {
            let at = WantView::new(&view.camera, view.size[1], 1.0);
            for (i, object) in view.instances.iter().enumerate() {
                if i % WANT_FRAMES != turn {
                    continue;
                }
                let Some(mesh) = self.meshes.get(object.mesh) else {
                    continue;
                };
                let parts: Vec<u16> = (0..mesh.parts.max(1)).collect();
                let seen = Seen {
                    mesh: object.mesh,
                    transform: &object.transform,
                    materials: &object.materials,
                };
                self.estimate(&at, &seen, &parts, &mut found);
            }
        }
        // A region's cloud and star textures span the sky, and grading tables the whole image,
        // so they want their finest level.
        let grading = self.weather.grading;
        let whole = [self.sky.clouds, self.sky.stars, grading.from, grading.to];
        for texture in whole.into_iter().flatten() {
            if self.textures.get(texture).is_some() {
                found.push(TextureWant {
                    texture,
                    level: 0,
                    distance: 0.0,
                });
            }
        }
        for want in found {
            self.wants
                .entry(want.texture)
                .and_modify(|(l, d)| (*l, *d) = ((*l).min(want.level), d.min(want.distance)))
                .or_insert((want.level, want.distance));
        }
    }

    /// Takes the wanted levels estimated since the last call, in texture order.
    pub fn take_wants(&mut self) -> Vec<TextureWant> {
        std::mem::take(&mut self.wants)
            .into_iter()
            .map(|(texture, (level, distance))| TextureWant {
                texture,
                level,
                distance,
            })
            .collect()
    }

    /// The wants of one object's drawn primitives `parts` in `view`. A mesh without texture
    /// coordinates shows one texel whatever the level, so it wants none.
    fn estimate(
        &self,
        view: &WantView,
        seen: &Seen<'_>,
        parts: &[u16],
        out: &mut Vec<TextureWant>,
    ) {
        let Some(mesh) = self.meshes.get(seen.mesh) else {
            return;
        };
        if !(mesh.uv_density.is_finite() && mesh.uv_density > 0.0) {
            return;
        }
        let sphere = world_sphere(mesh.bounds, seen.transform);
        let distance = (sphere.center.distance(view.eye) - sphere.radius).max(view.near);
        let m = seen.transform.matrix3;
        let scale = m
            .x_axis
            .length()
            .max(m.y_axis.length())
            .max(m.z_axis.length());
        let uv_density = if scale.is_finite() && scale > 0.0 {
            mesh.uv_density / scale
        } else {
            mesh.uv_density
        };
        for &part in parts {
            let Some(material) = self.material_of(seen.materials, part) else {
                continue;
            };
            for texture in material.textures.iter() {
                let Some(info) = self.textures.get(texture) else {
                    continue;
                };
                let density = uv_density * info.width as f32;
                out.push(TextureWant {
                    texture,
                    level: wanted_level(distance, view.fov_y, view.height, view.scale, density),
                    distance,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests;
