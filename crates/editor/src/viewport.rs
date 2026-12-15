//! The viewport's move handle (ENG-EDIT, Viewport): three axis arrows drawn over the
//! edit-mode world at the selection, picked with the cursor and dragged along their axis, in
//! world or local space, snapping to the grid while snapping is on.

use egui::{Color32, Id, Key, LayerId, Order, Pos2, Rect, Stroke, Ui};
use mudwright_core::math::{Quat, Vec3};

/// The handle's arrow length on screen, in points.
pub const HANDLE_LENGTH: f32 = 90.0;

/// How close to an arrow the cursor picks it, in points.
pub const HANDLE_PICK: f32 = 8.0;

/// The default grid that moves snap to, in meters.
pub const GRID: f32 = 1.0;

const COLORS: [Color32; 3] = [
    Color32::from_rgb(230, 70, 60),
    Color32::from_rgb(90, 200, 70),
    Color32::from_rgb(60, 120, 240),
];
const ACTIVE: Color32 = Color32::from_rgb(250, 220, 60);

/// The editor camera as the viewport draws it: it looks down its local -Z axis with +Y up,
/// as render's camera does, onto `rect` of the editor's screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportCamera {
    /// The position in world space.
    pub position: Vec3,
    /// The orientation in world space.
    pub rotation: Quat,
    /// The vertical field of view in radians.
    pub fov_y: f32,
    /// The near plane's distance in meters.
    pub near: f32,
    /// Where the viewport shows the world, in egui points.
    pub rect: Rect,
}

impl ViewportCamera {
    fn half_height(&self) -> f32 {
        (self.fov_y * 0.5).tan()
    }

    /// Where a world point shows in the viewport, `None` behind the near plane.
    pub fn project(&self, p: Vec3) -> Option<Pos2> {
        let c = self.rotation.inverse() * (p - self.position);
        if -c.z < self.near {
            return None;
        }
        let ty = self.half_height();
        let aspect = self.rect.width() / self.rect.height();
        let x = c.x / (-c.z * ty * aspect);
        let y = c.y / (-c.z * ty);
        let center = self.rect.center();
        Some(Pos2::new(
            center.x + x * self.rect.width() * 0.5,
            center.y - y * self.rect.height() * 0.5,
        ))
    }

    /// The ray from the camera through a viewport point, as an origin and a unit direction.
    pub fn ray(&self, at: Pos2) -> (Vec3, Vec3) {
        let ty = self.half_height();
        let aspect = self.rect.width() / self.rect.height();
        let center = self.rect.center();
        let x = (at.x - center.x) / (self.rect.width() * 0.5) * ty * aspect;
        let y = -(at.y - center.y) / (self.rect.height() * 0.5) * ty;
        (
            self.position,
            (self.rotation * Vec3::new(x, y, -1.0)).normalize(),
        )
    }

    /// The world length that shows as `points` on screen at `p`'s depth.
    fn world_length(&self, p: Vec3, points: f32) -> f32 {
        let depth = -(self.rotation.inverse() * (p - self.position)).z;
        points * 2.0 * depth * self.half_height() / self.rect.height()
    }
}

/// What the handle did in a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HandleDrag {
    /// An arrow was picked: a drag starts.
    Started,
    /// The drag shows the selection at this position.
    Moved(Vec3),
    /// The drag ended here, to be committed.
    Released(Vec3),
    /// Escape ended the drag: the selection goes back.
    Cancelled,
}

/// A drag in progress: the axis and where along it the cursor grabbed it.
#[derive(Debug, Clone, Copy)]
struct Grab {
    axis: usize,
    from: Vec3,
    at: f32,
}

/// The move handle of the viewport. It keeps the drag between frames.
#[derive(Debug, Clone)]
pub struct MoveHandle {
    /// The grid that moves snap to in meters, `None` while snapping is off.
    pub snap: Option<f32>,
    /// The axes' orientation: identity for world space, the selection's rotation for local.
    pub space: Quat,
    grab: Option<Grab>,
}

impl Default for MoveHandle {
    fn default() -> Self {
        Self {
            snap: Some(GRID),
            space: Quat::IDENTITY,
            grab: None,
        }
    }
}

impl MoveHandle {
    /// A handle in world space, snapping to [`GRID`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a drag is in progress.
    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    /// The axis directions and arrow tips of the handle at `at`.
    fn arrows(&self, view: &ViewportCamera, at: Vec3) -> [(Vec3, Vec3); 3] {
        let length = view.world_length(at, HANDLE_LENGTH);
        [Vec3::X, Vec3::Y, Vec3::Z].map(|a| {
            let dir = self.space * a;
            (dir, at + dir * length)
        })
    }

    /// The arrow under a viewport point, the nearest within [`HANDLE_PICK`].
    pub fn pick(&self, view: &ViewportCamera, at: Vec3, cursor: Pos2) -> Option<usize> {
        let base = view.project(at)?;
        self.arrows(view, at)
            .iter()
            .enumerate()
            .filter_map(|(i, (_, tip))| {
                let tip = view.project(*tip)?;
                Some((i, segment_distance(cursor, base, tip)))
            })
            .filter(|(_, d)| *d <= HANDLE_PICK)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Draws the handle at `at`, the selection's position, over the viewport, and follows the
    /// pointer: a press on an arrow starts a drag along its axis, moving the pointer moves
    /// the selection, and releasing it ends the drag; Escape cancels it.
    pub fn ui(&mut self, ui: &Ui, view: &ViewportCamera, at: Vec3) -> Option<HandleDrag> {
        let (pressed, released, down, origin, pos, escape) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.primary_down(),
                i.pointer.press_origin(),
                i.pointer.latest_pos(),
                i.key_pressed(Key::Escape),
            )
        });
        let mut event = None;
        if let Some(grab) = self.grab {
            if escape {
                self.grab = None;
                event = Some(HandleDrag::Cancelled);
            } else {
                let to = pos
                    .and_then(|p| self.along(view, &grab, p))
                    .unwrap_or(grab.from);
                if released || !down {
                    self.grab = None;
                    event = Some(HandleDrag::Released(to));
                } else {
                    event = Some(HandleDrag::Moved(to));
                }
            }
        } else if pressed
            && let Some(origin) = origin.filter(|o| view.rect.contains(*o))
            && let Some(axis) = self.pick(view, at, origin)
        {
            let dir = self.space * [Vec3::X, Vec3::Y, Vec3::Z][axis];
            let (o, d) = view.ray(origin);
            if let Some(t) = axis_param(at, dir, o, d) {
                self.grab = Some(Grab {
                    axis,
                    from: at,
                    at: t,
                });
                event = Some(HandleDrag::Started);
                // A press, move, and release within one frame is a whole drag.
                if let Some(to) = pos.and_then(|p| self.grab.and_then(|g| self.along(view, &g, p)))
                    && (released || !down)
                {
                    self.grab = None;
                    event = Some(HandleDrag::Released(to));
                }
            }
        }
        self.draw(ui, view, at, pos);
        event
    }

    /// Where the selection goes with the cursor at `p` during `grab`, snapped.
    fn along(&self, view: &ViewportCamera, grab: &Grab, p: Pos2) -> Option<Vec3> {
        let dir = self.space * [Vec3::X, Vec3::Y, Vec3::Z][grab.axis];
        let (o, d) = view.ray(p);
        let t = axis_param(grab.from, dir, o, d)?;
        let mut moved = grab.from + dir * (t - grab.at);
        if let Some(grid) = self.snap.filter(|g| *g > 0.0) {
            if self.space == Quat::IDENTITY {
                moved[grab.axis] = (moved[grab.axis] / grid).round() * grid;
            } else {
                let along = ((t - grab.at) / grid).round() * grid;
                moved = grab.from + dir * along;
            }
        }
        Some(moved)
    }

    fn draw(&self, ui: &Ui, view: &ViewportCamera, at: Vec3, cursor: Option<Pos2>) {
        let Some(base) = view.project(at) else {
            return;
        };
        let painter = ui
            .ctx()
            .layer_painter(LayerId::new(Order::Foreground, Id::unique("move handle")))
            .with_clip_rect(view.rect);
        let lit = self
            .grab
            .map(|g| g.axis)
            .or_else(|| cursor.and_then(|c| self.pick(view, at, c)));
        for (i, (_, tip)) in self.arrows(view, at).iter().enumerate() {
            let Some(tip) = view.project(*tip) else {
                continue;
            };
            let color = if lit == Some(i) { ACTIVE } else { COLORS[i] };
            painter.line_segment([base, tip], Stroke::new(3.0, color));
            painter.circle_filled(tip, 5.0, color);
        }
    }
}

/// The parameter of the point on the axis line `at + dir * t` closest to the ray `o + d * s`;
/// `None` when the ray runs along the axis.
fn axis_param(at: Vec3, dir: Vec3, o: Vec3, d: Vec3) -> Option<f32> {
    let w = at - o;
    let b = dir.dot(d);
    let denom = 1.0 - b * b;
    if denom < 1e-4 {
        return None;
    }
    Some((b * d.dot(w) - dir.dot(w)) / denom)
}

/// The distance from `p` to the segment from `a` to `b`.
fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(f32::EPSILON)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

#[cfg(test)]
mod tests {
    use egui::{Event, Modifiers, PointerButton, RawInput, Shape, Vec2};

    use super::*;

    /// A camera 10 m in front of the origin, looking down -Z onto an 800 × 600 viewport.
    fn view() -> ViewportCamera {
        ViewportCamera {
            position: Vec3::new(0.0, 0.0, 10.0),
            rotation: Quat::IDENTITY,
            fov_y: 60f32.to_radians(),
            near: 0.1,
            rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)),
        }
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// Runs one frame with these events, giving the handle's event and the drawn shapes.
    fn frame(
        ctx: &egui::Context,
        handle: &mut MoveHandle,
        at: Vec3,
        events: Vec<Event>,
    ) -> (Option<HandleDrag>, Vec<Shape>) {
        let input = RawInput {
            screen_rect: Some(view().rect),
            events,
            ..RawInput::default()
        };
        let mut got = None;
        let mut output = ctx.run_ui(input, |ui| got = handle.ui(ui, &view(), at));
        let shapes = std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
        (got, shapes.into_iter().map(|s| s.shape).collect())
    }

    #[test]
    fn projection_and_ray_agree() {
        let v = view();
        let p = Vec3::new(2.0, -1.0, -3.0);
        let screen = v.project(p).unwrap();
        let (o, d) = v.ray(screen);
        assert!(((p - o).normalize() - d).length() < 1e-5);
        assert_eq!(v.project(Vec3::ZERO), Some(Pos2::new(400.0, 300.0)));
        assert_eq!(v.project(Vec3::new(0.0, 0.0, 20.0)), None);
    }

    // req: ENG-EDIT-002
    #[test]
    fn the_handle_is_drawn_at_the_selection_and_picks_the_arrow_under_the_cursor() {
        let ctx = egui::Context::default();
        let mut handle = MoveHandle::new();
        let at = Vec3::new(2.0, 0.0, 0.0);
        let (event, shapes) = frame(&ctx, &mut handle, at, Vec::new());
        assert_eq!(event, None);
        let base = view().project(at).unwrap();
        let lines: Vec<_> = shapes
            .iter()
            .filter_map(|s| match s {
                Shape::LineSegment { points, .. } => Some(*points),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 3, "one arrow per axis");
        for line in &lines[..2] {
            assert!(line[0].distance(base) < 0.01);
            assert!((line[1].distance(base) - HANDLE_LENGTH).abs() < 1.0);
        }
        // +X points right, +Y up; +Z points at the camera, so it shows short.
        assert!(lines[0][1].x > base.x + 80.0);
        assert!(lines[1][1].y < base.y - 80.0);
        let right = base + Vec2::new(60.0, 3.0);
        assert_eq!(handle.pick(&view(), at, right), Some(0));
        assert_eq!(
            handle.pick(&view(), at, base + Vec2::new(2.0, -60.0)),
            Some(1)
        );
        assert_eq!(handle.pick(&view(), at, base + Vec2::new(60.0, 40.0)), None);
    }

    // req: ENG-EDIT-002
    #[test]
    fn dragging_an_arrow_moves_along_its_axis_snapped_and_releases_where_it_ends() {
        let ctx = egui::Context::default();
        let mut handle = MoveHandle::new();
        let at = Vec3::new(2.0, 0.0, 0.0);
        let base = view().project(at).unwrap();
        let grab = base + Vec2::new(50.0, 2.0);
        let (event, _) = frame(
            &ctx,
            &mut handle,
            at,
            vec![Event::PointerMoved(grab), button(grab, true)],
        );
        assert_eq!(event, Some(HandleDrag::Started));
        assert!(handle.dragging());
        // 1 m at 10 m depth is about 52 points on this viewport.
        let to = grab + Vec2::new(160.0, 25.0);
        let (event, shapes) = frame(&ctx, &mut handle, at, vec![Event::PointerMoved(to)]);
        assert_eq!(event, Some(HandleDrag::Moved(Vec3::new(5.0, 0.0, 0.0))));
        assert!(
            shapes.iter().any(|s| matches!(
                s,
                Shape::LineSegment { stroke, .. } if stroke.color == ACTIVE
            )),
            "the dragged arrow is lit"
        );
        let (event, _) = frame(&ctx, &mut handle, at, vec![button(to, false)]);
        assert_eq!(event, Some(HandleDrag::Released(Vec3::new(5.0, 0.0, 0.0))));
        assert!(!handle.dragging());

        // Without snapping, the drag follows the cursor exactly.
        handle.snap = None;
        frame(&ctx, &mut handle, at, vec![button(grab, true)]);
        let (event, _) = frame(&ctx, &mut handle, at, vec![Event::PointerMoved(to)]);
        let Some(HandleDrag::Moved(p)) = event else {
            panic!("no move: {event:?}");
        };
        assert!(p.x > 4.8 && p.x < 5.3 && p.x.fract() != 0.0, "{p}");
        assert_eq!((p.y, p.z), (0.0, 0.0));
        frame(&ctx, &mut handle, at, vec![button(to, false)]);
    }

    // req: ENG-EDIT-002
    #[test]
    fn escape_cancels_a_drag_and_a_press_off_the_handle_starts_none() {
        let ctx = egui::Context::default();
        let mut handle = MoveHandle::new();
        let at = Vec3::new(2.0, 0.0, 0.0);
        let base = view().project(at).unwrap();
        let off = base + Vec2::new(60.0, 40.0);
        let (event, _) = frame(&ctx, &mut handle, at, vec![button(off, true)]);
        assert_eq!(event, None);
        frame(&ctx, &mut handle, at, vec![button(off, false)]);

        let grab = base + Vec2::new(2.0, -50.0);
        let (event, _) = frame(&ctx, &mut handle, at, vec![button(grab, true)]);
        assert_eq!(event, Some(HandleDrag::Started));
        let escape = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let (event, _) = frame(&ctx, &mut handle, at, vec![escape]);
        assert_eq!(event, Some(HandleDrag::Cancelled));
        assert!(!handle.dragging());
    }

    #[test]
    fn local_space_snaps_along_the_rotated_axis() {
        let ctx = egui::Context::default();
        let mut handle = MoveHandle::new();
        handle.space = Quat::from_rotation_z(30f32.to_radians());
        let at = Vec3::new(0.3, 0.0, 0.0);
        let base = view().project(at).unwrap();
        let dir = Vec2::new(30f32.to_radians().cos(), -30f32.to_radians().sin());
        frame(&ctx, &mut handle, at, vec![button(base + dir * 50.0, true)]);
        let (event, _) = frame(
            &ctx,
            &mut handle,
            at,
            vec![Event::PointerMoved(base + dir * 160.0)],
        );
        let Some(HandleDrag::Moved(p)) = event else {
            panic!("no move: {event:?}");
        };
        let along = (p - at).length();
        assert!(
            (along - along.round()).abs() < 1e-4 && along >= 1.0,
            "{along}"
        );
        assert!(((p - at).normalize() - handle.space * Vec3::X).length() < 1e-4);
    }
}
