//! The scenery scatter brush (ENG-EDIT, Scenery scatter brush): a stroke paints scenery items
//! of a preset onto the ground, or erases the preset's items, in one commit to the active
//! place entry.

use mudwright_content::{Entry, ScatterPreset, Value, ValueKind};
use mudwright_core::math::{EulerRot, Quat, Vec2, Vec3};
use mudwright_world::SimRandom;

use crate::rewrite::EntryOp;
use crate::sources::Commit;

/// The field of a place entry that holds its scenery items.
const SCENERY: &str = "scenery";

/// How often a stroke tries to find a spot for one item before it leaves the item out.
const TRIES: usize = 30;

/// One brush stroke: where the brush was on the ground as the mouse moved with the button
/// held, in region space, and its radius. It covers every point within the radius of the
/// path through those points.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    /// The brush's centers, in order.
    pub path: Vec<Vec3>,
    /// The brush's radius, in meters.
    pub radius: f32,
}

/// The ground under a point, as a ray cast down finds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ground {
    /// Where the ray hit.
    pub point: Vec3,
    /// The surface normal there.
    pub normal: Vec3,
}

/// A scenery item a stroke paints.
#[derive(Debug, Clone, PartialEq)]
pub struct ScatterItem {
    /// The asset's logical path.
    pub asset: String,
    /// Its position, in region space.
    pub position: Vec3,
    /// Its rotation as a place entry writes it: degrees about X, Y, and Z.
    pub rotation: [f32; 3],
    /// Its uniform scale.
    pub scale: f32,
}

impl ScatterItem {
    /// The item as a place entry's scenery item.
    pub fn value(&self) -> ValueKind {
        let float = |v: f32| Value {
            // The shortest text of the stored `f32`, which reads back as the same value.
            kind: ValueKind::Float(v.to_string().parse().unwrap_or(f64::from(v))),
            span: 0..0,
        };
        let field = |key: &str, kind: ValueKind| (key.to_owned(), 0..0, Value { kind, span: 0..0 });
        let list = |v: [f32; 3]| ValueKind::Array(v.map(float).to_vec());
        ValueKind::Table(vec![
            field("asset", ValueKind::String(self.asset.clone())),
            field("position", list(self.position.to_array())),
            field("rotation", list(self.rotation)),
            field("scale", float(self.scale).kind),
        ])
    }
}

impl Stroke {
    /// How far `p` is from the stroke's path, on the ground plane.
    fn distance(&self, p: Vec2) -> f32 {
        let flat = |v: Vec3| Vec2::new(v.x, v.z);
        match self.path.as_slice() {
            [] => f32::INFINITY,
            [one] => flat(*one).distance(p),
            path => path
                .windows(2)
                .map(|w| {
                    let (a, b) = (flat(w[0]), flat(w[1]));
                    let ab = b - a;
                    let t = if ab.length_squared() > 0.0 {
                        ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    (a + ab * t).distance(p)
                })
                .fold(f32::INFINITY, f32::min),
        }
    }

    fn covers(&self, p: Vec2) -> bool {
        self.distance(p) <= self.radius
    }

    /// The stroke's box on the ground plane, as (min, max).
    fn bounds(&self) -> (Vec2, Vec2) {
        let r = Vec2::splat(self.radius);
        self.path.iter().fold(
            (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
            |(lo, hi), p| {
                let p = Vec2::new(p.x, p.z);
                (lo.min(p - r), hi.max(p + r))
            },
        )
    }

    /// The area the stroke covers, in square meters, counted on a grid of a sixteenth of
    /// the radius.
    pub fn area(&self) -> f32 {
        if self.path.is_empty() || self.radius <= 0.0 {
            return 0.0;
        }
        let cell = self.radius / 16.0;
        let (lo, hi) = self.bounds();
        let (nx, nz) = (
            ((hi.x - lo.x) / cell).ceil() as usize,
            ((hi.y - lo.y) / cell).ceil() as usize,
        );
        let mut inside = 0usize;
        for i in 0..nx {
            for j in 0..nz {
                let c = lo + Vec2::new((i as f32 + 0.5) * cell, (j as f32 + 0.5) * cell);
                inside += usize::from(self.covers(c));
            }
        }
        inside as f32 * cell * cell
    }
}

/// A seed for a new stroke: each stroke scatters differently.
pub fn fresh_seed() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STROKES: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    now ^ STROKES
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// The asset scenery items of a place entry, with their positions, in list order; `None` for
/// items that aren't assets or have no valid position.
fn scenery(place: &Entry) -> Vec<Option<(&str, Vec3)>> {
    let Some(ValueKind::Array(items)) = place.fields.get(SCENERY).map(|v| &v.kind) else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let asset = item.get("asset").and_then(Value::as_str)?;
            let ValueKind::Array(p) = &item.get("position")?.kind else {
                return None;
            };
            let n = |v: &Value| match v.kind {
                ValueKind::Float(f) => Some(f as f32),
                ValueKind::Int(i) => Some(i as f32),
                _ => None,
            };
            match p.as_slice() {
                [x, y, z] => Some((asset, Vec3::new(n(x)?, n(y)?, n(z)?))),
                _ => None,
            }
        })
        .collect()
}

/// Rounds to `step`, so the source text stays short.
fn round(v: f32, step: f32) -> f32 {
    (v / step).round() * step
}

/// The items one stroke paints: about the preset's density times the stroke's area, each
/// on the ground that `ground` finds below a point of the ground plane, none closer to
/// another or to an item of the preset's assets already in `place` than the preset's
/// spacing. An item whose spot has no ground, or ground steeper than the slope limit, is
/// left out, so the density holds on the ground the brush may paint.
pub fn scatter(
    place: &Entry,
    preset: &ScatterPreset,
    stroke: &Stroke,
    seed: u64,
    mut ground: impl FnMut(Vec2) -> Option<Ground>,
) -> Vec<ScatterItem> {
    let mut random = SimRandom::seeded(seed);
    let count = (preset.density * stroke.area()).round() as usize;
    let (lo, hi) = stroke.bounds();
    let mut taken: Vec<Vec2> = scenery(place)
        .into_iter()
        .flatten()
        .filter(|(asset, _)| preset.has_asset(asset))
        .map(|(_, p)| Vec2::new(p.x, p.z))
        .collect();
    let weights: Vec<f32> = preset.assets.iter().map(|(_, w)| *w).collect();
    let mut items = Vec::new();
    for _ in 0..count {
        let spot = (0..TRIES).find_map(|_| {
            let p = Vec2::new(random.range(lo.x, hi.x), random.range(lo.y, hi.y));
            let p = Vec2::new(round(p.x, 0.001), round(p.y, 0.001));
            let free = taken.iter().all(|t| t.distance(p) >= preset.spacing);
            (stroke.covers(p) && free).then_some(p)
        });
        let Some(spot) = spot else {
            continue;
        };
        let (Some(pick), yaw, scale, sink) = (
            random.pick(&weights),
            random.range(preset.rotation[0], preset.rotation[1]),
            random.range(preset.scale[0], preset.scale[1]),
            random.range(preset.sink[0], preset.sink[1]),
        ) else {
            continue;
        };
        let Some(hit) = ground(spot) else {
            continue;
        };
        let normal = hit.normal.normalize_or(Vec3::Y);
        let slope = normal.y.clamp(-1.0, 1.0).acos().to_degrees();
        if slope > preset.slope_limit {
            continue;
        }
        let turn = Quat::from_rotation_y(yaw.to_radians());
        let rotation = if preset.align {
            Quat::from_rotation_arc(Vec3::Y, normal) * turn
        } else {
            turn
        };
        let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
        let degrees = |r: f32| round(r.to_degrees(), 0.01);
        taken.push(spot);
        items.push(ScatterItem {
            asset: preset.assets[pick].0.clone(),
            position: Vec3::new(spot.x, round(hit.point.y - sink, 0.001), spot.y),
            rotation: [degrees(x), degrees(y), degrees(z)],
            scale: round(scale, 0.001),
        });
    }
    items
}

/// The commit that adds `items` to the scenery of `place`, `None` if there are none.
pub fn scatter_commit(place: &Entry, items: &[ScatterItem]) -> Option<Commit> {
    if items.is_empty() {
        return None;
    }
    let op = EntryOp::Push {
        kind: place.kind.clone(),
        id: place.id.clone(),
        path: vec![SCENERY.to_owned()],
        items: items.iter().map(ScatterItem::value).collect(),
    };
    Some(Commit::new(&format!("scatter {} items in {}", items.len(), place.id)).op(&place.file, op))
}

/// The commit that removes the scenery items of the preset's assets under the stroke from
/// `place`, `None` if there are none.
pub fn erase_commit(place: &Entry, preset: &ScatterPreset, stroke: &Stroke) -> Option<Commit> {
    let gone: Vec<usize> = scenery(place)
        .into_iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let (asset, p) = item?;
            (preset.has_asset(asset) && stroke.covers(Vec2::new(p.x, p.z))).then_some(i)
        })
        .collect();
    if gone.is_empty() {
        return None;
    }
    // From the back, so each index still names its item.
    let commit = gone.iter().rev().fold(
        Commit::new(&format!("erase {} items in {}", gone.len(), place.id)),
        |commit, i| {
            commit.op(
                &place.file,
                EntryOp::Remove {
                    kind: place.kind.clone(),
                    id: place.id.clone(),
                    path: vec![SCENERY.to_owned(), i.to_string()],
                },
            )
        },
    );
    Some(commit)
}
