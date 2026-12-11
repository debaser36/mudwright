//! The Hold state's screen (ENG-UI, Screens of the built-in states): a fade to black, with a
//! small indicator once it has shown for 1 s. Render-extract decides whether a frame draws
//! it, after the screens' step 4 (ENG-LOOP, Hold), so it isn't on the screen stack: it is
//! drawn beneath the active screens' draw list, in Hold and in any frame that finds the
//! surroundings the player needs missing.

use std::time::Duration;

use mudwright_core::math::Vec2;
use mudwright_ui::{DrawList, DrawTexture, Quad, Rect, Viewport};

/// How long the fade shows before its indicator appears.
pub const HOLD_INDICATOR_DELAY: Duration = Duration::from_secs(1);
/// The indicator's side, in UI units.
pub const HOLD_INDICATOR_SIZE: f32 = 24.0;
/// The indicator's distance from the window's bottom and right edges, in UI units.
const MARGIN: f32 = 48.0;
/// One pulse of the indicator's opacity.
const PULSE: f32 = 1.2;

/// The fade's time on screen, frame by frame.
#[derive(Debug, Default)]
pub struct HoldFade {
    /// How long the fade has shown in an unbroken run of frames, if this frame draws it.
    shown: Option<Duration>,
}

impl HoldFade {
    /// A frame's drawing: with `fade`, the fade and, once it has shown for
    /// [`HOLD_INDICATOR_DELAY`] in a row, the indicator, beneath `screens`; without, `screens`
    /// alone, and the next fade starts over. `frame_time` is the real time since the
    /// previous frame.
    pub fn draw(
        &mut self,
        fade: bool,
        frame_time: Duration,
        viewport: Viewport,
        screens: &DrawList,
    ) -> DrawList {
        self.shown = fade.then(|| self.shown.map_or(Duration::ZERO, |s| s + frame_time));
        let Some(shown) = self.shown else {
            return screens.clone();
        };
        let size = Vec2::new(viewport.width_px as f32, viewport.height_px as f32);
        let mut quads = vec![quad(Rect::new(Vec2::ZERO, size), [0, 0, 0, 255])];
        if shown >= HOLD_INDICATOR_DELAY {
            let scale = viewport.scale();
            let side = Vec2::splat(HOLD_INDICATOR_SIZE * scale);
            let at = size - Vec2::splat(MARGIN * scale) - side;
            // Pulses between a third and all of its opacity, premultiplied.
            let t = (shown - HOLD_INDICATOR_DELAY).as_secs_f32() / PULSE;
            let pulse = 0.5 - 0.5 * (t * std::f32::consts::TAU).cos();
            let a = ((1.0 + 2.0 * pulse) / 3.0 * 255.0).round() as u8;
            quads.push(quad(Rect::new(at, side), [a, a, a, a]));
        }
        quads.extend_from_slice(&screens.quads);
        DrawList { quads }
    }

    /// Whether the last frame drew the indicator.
    pub fn indicator_shown(&self) -> bool {
        self.shown.is_some_and(|s| s >= HOLD_INDICATOR_DELAY)
    }
}

fn quad(rect: Rect, color: [u8; 4]) -> Quad {
    Quad {
        rect,
        uv: Rect::new(Vec2::ZERO, Vec2::ONE),
        texture: DrawTexture::None,
        color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(16_667);

    fn screens() -> DrawList {
        DrawList {
            quads: vec![quad(
                Rect::new(Vec2::new(10.0, 10.0), Vec2::splat(5.0)),
                [255, 0, 0, 255],
            )],
        }
    }

    fn covers(q: &Quad, v: Viewport) -> bool {
        q.rect == Rect::new(Vec2::ZERO, Vec2::new(v.width_px as f32, v.height_px as f32))
            && q.color == [0, 0, 0, 255]
            && q.texture == DrawTexture::None
    }

    // req: ENG-LOOP-053
    #[test]
    fn the_fade_covers_the_window_beneath_the_screens_and_the_indicator_follows_after_1_s() {
        let v = Viewport::new(1280, 720);
        let mut hold = HoldFade::default();
        let s = screens();
        // Without the fade, the screens alone.
        assert_eq!(hold.draw(false, FRAME, v, &s), s);
        // The first frame of the fade: opaque black over the whole window, the screens on top.
        let first = hold.draw(true, FRAME, v, &s);
        assert_eq!(first.quads.len(), 2);
        assert!(covers(&first.quads[0], v), "{:?}", first.quads[0]);
        assert_eq!(first.quads[1..], s.quads[..]);
        assert!(!hold.indicator_shown());
        // 59 more frames are 0.98 s: still no indicator; the 61st shows it.
        for _ in 0..59 {
            assert_eq!(hold.draw(true, FRAME, v, &s).quads.len(), 2);
        }
        let later = hold.draw(true, FRAME, v, &s);
        assert!(hold.indicator_shown());
        assert_eq!(later.quads.len(), 3);
        assert!(covers(&later.quads[0], v));
        let indicator = later.quads[1];
        // Small, at the bottom right, inside the window; 720 px is 2/3 of a UI unit each.
        let side = HOLD_INDICATOR_SIZE * v.scale();
        assert_eq!(indicator.rect.size(), Vec2::splat(side));
        assert!(indicator.rect.max.x < 1280.0 && indicator.rect.max.y < 720.0);
        assert!(indicator.rect.min.x > 1000.0 && indicator.rect.min.y > 600.0);
        assert!(indicator.color[3] > 0);
        assert_eq!(later.quads[2..], s.quads[..]);
        // A frame without the fade ends it: the next fade starts over without the indicator.
        assert_eq!(hold.draw(false, FRAME, v, &s), s);
        assert_eq!(hold.draw(true, FRAME, v, &s).quads.len(), 2);
        assert!(!hold.indicator_shown());
    }
}
