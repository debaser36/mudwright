//! Render's frame work in the main loop: the frame view decided at render-extract, drawn and
//! handed to the present thread (ENG-ARCH, Frame sequence, step 6; ENG-REN, Presentation).

use std::time::Instant;

use mudwright_render::{Gpu, GraphicsSettings, Passes, PresentTarget, Presenter, Scene};

use crate::view::FrameView;

/// The GPU device, render's passes, and the present thread.
pub struct Renderer {
    // The present thread stops before the GPU device drops.
    presenter: Presenter,
    /// The GPU device.
    pub gpu: Gpu,
    /// Render's passes.
    pub passes: Passes,
    vsync: bool,
    submitted: u64,
}

impl Renderer {
    /// Render on `gpu`, presenting to `target` with the run's vsync
    /// ([`mudwright_render::Options::vsync`]).
    pub fn new(mut gpu: Gpu, target: impl PresentTarget, vsync: bool) -> std::io::Result<Self> {
        let passes = Passes::new(&mut gpu);
        Ok(Self {
            gpu,
            passes,
            presenter: Presenter::start(target)?,
            vsync,
            submitted: 0,
        })
    }

    /// Draws a frame of `view` from `scene` at `output`, the window's size in physical pixels,
    /// and hands it to the present thread. A frame that draws the world also estimates the
    /// wanted mip levels of what it shows, which the scene keeps for the texture stream
    /// ([`Scene::estimate_wants`]). Every frame drawn, with the world or without it, uploads
    /// the next chunks of the scene's terrain, and the scene gets render's report of the
    /// terrain uploaded (ENG-TER, Uploads). A hidden window, a failed GPU, and a frame past the
    /// present deadline draw and submit nothing. Returns whether the frame was submitted.
    pub fn frame(
        &mut self,
        view: FrameView,
        scene: &mut Scene,
        settings: &GraphicsSettings,
        output: (u32, u32),
        frame_start: Instant,
    ) -> bool {
        scene.rendered = true;
        let texture = if view == FrameView::Hidden || self.gpu.failure().is_some() {
            None
        } else {
            self.presenter.wait_for_output(frame_start).texture
        };
        let Some(texture) = texture else {
            self.skip(scene);
            return false;
        };
        self.gpu.begin_frame();
        if view.draws_world() {
            let (w, h) = settings.render_size(output);
            let aspect = w as f32 / h.max(1) as f32;
            let prepared = scene.prepare(aspect, settings);
            for warning in &prepared.warnings {
                log::warn!("{warning}");
            }
            scene.estimate_wants(&prepared, output.1, settings);
            self.passes
                .draw_world(&mut self.gpu, scene, &prepared, output, settings, texture);
        } else {
            for warning in scene.skip_frame() {
                log::warn!("{warning}");
            }
            self.passes.upload_terrain(&mut self.gpu, scene);
            self.passes.draw(&mut self.gpu, output, settings, texture);
        }
        scene.uploaded_terrain = self.passes.uploaded_terrain();
        scene.uploaded_next_terrain = self.passes.uploaded_next_terrain();
        self.presenter.submit(&self.passes, texture, self.vsync);
        self.submitted += 1;
        true
    }

    fn skip(&mut self, scene: &mut Scene) {
        for warning in scene.skip_frame() {
            log::warn!("{warning}");
        }
        self.passes.skip_frame();
    }

    /// The frames handed to the present thread.
    pub fn submitted(&self) -> u64 {
        self.submitted
    }

    /// The frames the present thread presented.
    pub fn presented(&self) -> u64 {
        self.presenter.presented()
    }

    /// Whether the present thread found the surface outdated since the last call.
    pub fn take_outdated(&mut self) -> bool {
        self.presenter.take_outdated()
    }
}

#[cfg(test)]
mod tests;
