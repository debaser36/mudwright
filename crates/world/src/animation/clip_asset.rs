//! The animation clip asset kind (ENG-ANIM, Skeletons and clips): each named animation of a
//! glTF or GLB file cooks to a clip sub-asset of the file, resampled to [`SAMPLE_RATE`], with
//! quantized rotations and constant tracks stored once. An invalid animation cooks to a clip
//! whose load fails, naming its file and sub-asset, so it plays as the clip placeholder while
//! the file's mesh and other clips cook as usual (ENG-ANIM, Streaming, hot reload, and
//! failures).

use std::any::Any;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use mudwright_assets::{
    AddsTo, AssetKind, AssetRef, Assets, CookFn, CookOutput, CookedPart, LoadFn, LogicalPath,
    normalize_name,
};
use mudwright_core::math::{Quat, Vec3};
use mudwright_gltf::{Gltf, Value, array, index, load_buffers, name, parse};

use super::{Clip, SAMPLE_RATE, Track};

/// The kind's name.
pub const CLIP_KIND: &str = "animation_clip";
/// The kind's cook version.
const COOK_VERSION: u32 = 1;
/// A cooked clip's first byte: a clip follows.
const VALID: u8 = 0;
/// A cooked clip's first byte: the animation was invalid, and its error follows.
const INVALID: u8 = 1;
/// The longest an animation may be, in seconds; a longer one is invalid, so a bad keyframe
/// time can't make the cook resample millions of keys.
const MAX_LENGTH: f32 = 600.0;
/// The most keys a file's animations may be resampled to together, about 100 minutes of 100
/// bones that each rotate and move (ENG-MOD-034).
const MAX_KEYS: usize = 36_000_000;
/// Two samples of a track closer than this are the same, so a track whose samples all are
/// is stored once.
const SAME: f32 = 1.0e-6;

/// The animation clip kind, which adds a sub-asset to every `.gltf` and `.glb` file for each
/// of its named animations. A failed clip has the clip placeholder ([`Clip::placeholder`]).
pub fn clip_kind() -> AssetKind {
    let cook: CookFn = Box::new(|input, read| cook(input.bytes, input.file, read));
    let load: LoadFn = Arc::new(|_, bytes| {
        let clip = decode(&bytes.into_vec())?;
        Ok(Arc::new(clip) as Arc<dyn Any + Send + Sync>)
    });
    AssetKind {
        name: CLIP_KIND.to_owned(),
        extensions: Vec::new(),
        cook_version: COOK_VERSION,
        settings: BTreeMap::new(),
        cook,
        load: Some(load),
        placeholder: true,
        adds_to: Some(AddsTo {
            extensions: vec!["gltf".to_owned(), "glb".to_owned()],
            sub_asset: None,
        }),
    }
}

/// The clip an asset path names, as loaded, or the clip placeholder while it isn't loaded or
/// if it failed.
pub fn loaded_clip(assets: &Assets, path: &str) -> Arc<Clip> {
    AssetRef::parse(path)
        .ok()
        .and_then(|r| assets.value(r.id()))
        .and_then(|v| v.downcast::<Clip>().ok())
        .unwrap_or_else(|| Arc::new(Clip::placeholder(path)))
}

fn cook(
    bytes: &[u8],
    file: &Path,
    read: &dyn Fn(&Path) -> Option<Vec<u8>>,
) -> Result<CookOutput, String> {
    let (doc, bin) = parse(bytes)?;
    let mut out = CookOutput::default();
    let animations = array(&doc, "animations");
    if animations.is_empty() {
        return Ok(out);
    }
    let (buffers, other_files) = load_buffers(&doc, bin, file, read)?;
    out.other_files = other_files;
    let g = Gltf::new(&doc, buffers);
    let path = LogicalPath::of_source(file)
        .map_err(|e| format!("the file has no valid logical path: {e}"))?;
    let shown = file.to_string_lossy().replace('\\', "/");
    let mut keys = 0;
    for (i, animation) in animations.iter().enumerate() {
        let raw = name(animation);
        if raw.is_empty() {
            out.warnings.push(format!(
                "animation {i} has no name, so nothing can refer to it; it isn't cooked"
            ));
            continue;
        }
        let asset = format!("{path}#{}", normalize_name(raw));
        let part = match import(&g, animation, &mut keys) {
            Ok((length, tracks)) => encode(&asset, length, &tracks),
            Err(e) => {
                let error =
                    format!("{shown}: the animation `{raw}`, sub-asset `{asset}`, is invalid: {e}");
                out.warnings
                    .push(format!("{error}; it plays as the bind pose"));
                let mut w = Writer(vec![INVALID]);
                w.str(&error);
                w.0
            }
        };
        out.assets.push(CookedPart {
            sub_asset: Some(raw.to_owned()),
            parts: vec![part],
            references: Vec::new(),
            kind: None,
        });
    }
    Ok(out)
}

/// How a sampler interpolates between its keyframes.
#[derive(Clone, Copy, PartialEq)]
enum Interpolation {
    Step,
    Linear,
    Cubic,
}

/// One animated property of a node: its keyframe times, and per keyframe its values, which
/// for a cubic spline are the in-tangent, the value, and the out-tangent.
struct Channel {
    times: Vec<f32>,
    values: Vec<f32>,
    components: usize,
    interpolation: Interpolation,
}

impl Channel {
    /// The value of keyframe `k`, or of its tangent `offset` (0 in, 2 out) for a cubic spline.
    fn key(&self, k: usize, offset: usize) -> &[f32] {
        let per = if self.interpolation == Interpolation::Cubic {
            3
        } else {
            1
        };
        let start = (k * per + if per == 3 { offset } else { 0 }) * self.components;
        &self.values[start..start + self.components]
    }

    /// The value at `time`, which holds the first and last keyframes' values outside them.
    fn sample(&self, time: f32) -> Vec<f32> {
        let last = self.times.len() - 1;
        let k = self.times.partition_point(|&t| t <= time);
        if k == 0 {
            return self.key(0, 1).to_vec();
        }
        if k > last {
            return self.key(last, 1).to_vec();
        }
        let (a, b) = (k - 1, k);
        let span = self.times[b] - self.times[a];
        let u = if span > 0.0 {
            (time - self.times[a]) / span
        } else {
            1.0
        };
        let (va, vb) = (self.key(a, 1), self.key(b, 1));
        match self.interpolation {
            Interpolation::Step => va.to_vec(),
            Interpolation::Linear if self.components == 4 => {
                let q = |v: &[f32]| Quat::from_xyzw(v[0], v[1], v[2], v[3]).normalize();
                mudwright_render::slerp_shortest(q(va), q(vb), u)
                    .to_array()
                    .to_vec()
            }
            Interpolation::Linear => va.iter().zip(vb).map(|(x, y)| x + (y - x) * u).collect(),
            Interpolation::Cubic => {
                let (out_a, in_b) = (self.key(a, 2), self.key(b, 0));
                let (u2, u3) = (u * u, u * u * u);
                let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
                let h10 = u3 - 2.0 * u2 + u;
                let h01 = -2.0 * u3 + 3.0 * u2;
                let h11 = u3 - u2;
                (0..self.components)
                    .map(|i| {
                        h00 * va[i] + h10 * span * out_a[i] + h01 * vb[i] + h11 * span * in_b[i]
                    })
                    .collect()
            }
        }
    }
}

/// Reads one sampler of an animation as a channel of `components` values per keyframe.
fn channel(g: &Gltf<'_>, sampler: &Value, components: usize) -> Result<Channel, String> {
    let interpolation = match sampler.get("interpolation").and_then(Value::as_str) {
        None | Some("LINEAR") => Interpolation::Linear,
        Some("STEP") => Interpolation::Step,
        Some("CUBICSPLINE") => Interpolation::Cubic,
        Some(other) => return Err(format!("its interpolation `{other}` doesn't exist")),
    };
    let input = index(sampler, "input").ok_or("it has no input")?;
    let output = index(sampler, "output").ok_or("it has no output")?;
    let (times, n) = g.accessor(input)?;
    if n != 1 {
        return Err(format!("its times have {n} components in place of 1"));
    }
    let (values, n) = g.accessor(output)?;
    if n != components {
        return Err(format!(
            "its values have {n} components in place of {components}"
        ));
    }
    if times.is_empty() {
        return Err("it has no keyframes".into());
    }
    let per = if interpolation == Interpolation::Cubic {
        3
    } else {
        1
    };
    if values.len() != times.len() * per * components {
        return Err(format!(
            "it has {} values for {} keyframes",
            values.len() / components,
            times.len()
        ));
    }
    if times.iter().any(|t| !t.is_finite() || *t < 0.0) || times.windows(2).any(|w| w[1] < w[0]) {
        return Err("its times aren't increasing from 0".into());
    }
    if values.iter().any(|v| !v.is_finite()) {
        return Err("a value isn't a finite number".into());
    }
    Ok(Channel {
        times: times.iter().map(|&t| t as f32).collect(),
        values: values.iter().map(|&v| v as f32).collect(),
        components,
        interpolation,
    })
}

/// An animation's length and its tracks, one per named node it rotates or moves; a node's
/// unanimated rotation is its rest rotation. Scale and morph weights aren't played. `keys`
/// counts the file's resampled keys, and an animation that takes it past [`MAX_KEYS`] fails.
fn import(g: &Gltf<'_>, animation: &Value, keys: &mut usize) -> Result<(f32, Vec<Track>), String> {
    let nodes = array(g.doc, "nodes");
    let samplers = array(animation, "samplers");
    // Per node: its rotation and translation channels.
    let mut animated: BTreeMap<usize, [Option<Channel>; 2]> = BTreeMap::new();
    for (c, ch) in array(animation, "channels").iter().enumerate() {
        let target = ch
            .get("target")
            .ok_or(format!("channel {c} has no target"))?;
        let slot = match target.get("path").and_then(Value::as_str) {
            Some("rotation") => 0,
            Some("translation") => 1,
            Some("scale" | "weights") => continue,
            other => {
                return Err(format!(
                    "channel {c} animates {other:?}, which isn't a path"
                ));
            }
        };
        // A target node from an extension, or one without a name, can't match a bone.
        let Some(node) = index(target, "node") else {
            continue;
        };
        let n = nodes.get(node).ok_or(format!(
            "channel {c} targets node {node}, which doesn't exist"
        ))?;
        if name(n).is_empty() {
            continue;
        }
        let sampler = index(ch, "sampler")
            .and_then(|s| samplers.get(s))
            .ok_or(format!("channel {c}'s sampler doesn't exist"))?;
        let components = if slot == 0 { 4 } else { 3 };
        let read = channel(g, sampler, components).map_err(|e| format!("channel {c}: {e}"))?;
        animated.entry(node).or_default()[slot] = Some(read);
    }
    let length = animated
        .values()
        .flatten()
        .flatten()
        .filter_map(|c| c.times.last().copied())
        .fold(0.0f32, f32::max);
    if length > MAX_LENGTH {
        return Err(format!(
            "it is {length} s long, longer than the {MAX_LENGTH} s an animation may be"
        ));
    }
    let count = if length > 0.0 {
        (length * SAMPLE_RATE).ceil() as usize + 1
    } else {
        1
    };
    let channels = animated.values().flatten().flatten().count();
    let total = keys.saturating_add(count.saturating_mul(channels));
    if total > MAX_KEYS {
        return Err(format!(
            "with it, the file's animations are resampled to more than {MAX_KEYS} keys"
        ));
    }
    *keys = total;
    let at = |k: usize| {
        if count > 1 {
            length * k as f32 / (count - 1) as f32
        } else {
            0.0
        }
    };
    let mut tracks = Vec::new();
    for (node, [rotation, translation]) in &animated {
        let rotations = match rotation {
            Some(ch) => {
                let mut out = Vec::with_capacity(count);
                for k in 0..count {
                    let v = ch.sample(at(k));
                    let q = Quat::from_xyzw(v[0], v[1], v[2], v[3]);
                    if q.length() < 1.0e-6 {
                        return Err(format!(
                            "node `{}` has a rotation of zero length",
                            name(&nodes[*node])
                        ));
                    }
                    out.push(quantized(q.normalize()));
                }
                out
            }
            None => vec![quantized(g.local(*node).to_scale_rotation_translation().1)],
        };
        let translations: Vec<Vec3> = translation.as_ref().map_or_else(Vec::new, |ch| {
            (0..count)
                .map(|k| Vec3::from_slice(&ch.sample(at(k))))
                .collect()
        });
        tracks.push(Track {
            bone: name(&nodes[*node]).to_owned(),
            rotations: once_if_constant(rotations, |a, b| a.dot(*b).abs() >= 1.0 - SAME),
            translations: once_if_constant(translations, |a, b| a.distance(*b) < SAME),
        });
    }
    Ok((length, tracks))
}

/// A channel's samples, or its first alone if all are the same.
fn once_if_constant<T: Copy>(samples: Vec<T>, same: impl Fn(&T, &T) -> bool) -> Vec<T> {
    match samples.first() {
        Some(first) if samples.iter().all(|s| same(first, s)) => vec![*first],
        _ => samples,
    }
}

/// A rotation's components as 16-bit integers, its `w` not negative.
fn quantize(q: Quat) -> [i16; 4] {
    let q = if q.w < 0.0 { -q } else { q };
    q.to_array()
        .map(|x| (x.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
}

fn dequantize(q: [i16; 4]) -> Quat {
    let [x, y, z, w] = q.map(|x| f32::from(x) / f32::from(i16::MAX));
    let q = Quat::from_xyzw(x, y, z, w);
    if q.length() < 1.0e-3 {
        Quat::IDENTITY
    } else {
        q.normalize()
    }
}

/// A rotation as it comes back from its cooked form.
fn quantized(q: Quat) -> Quat {
    dequantize(quantize(q))
}

fn encode(asset: &str, length: f32, tracks: &[Track]) -> Vec<u8> {
    let mut w = Writer(vec![VALID]);
    w.str(asset);
    w.f32(length);
    w.len(tracks.len());
    for t in tracks {
        w.str(&t.bone);
        w.len(t.rotations.len());
        for q in &t.rotations {
            for x in quantize(*q) {
                w.0.extend_from_slice(&x.to_le_bytes());
            }
        }
        w.len(t.translations.len());
        for p in &t.translations {
            for x in p.to_array() {
                w.f32(x);
            }
        }
    }
    w.0
}

fn decode(bytes: &[u8]) -> Result<Clip, String> {
    let mut r = Reader { bytes, at: 0 };
    match r.take(1)?[0] {
        VALID => {}
        INVALID => return Err(r.str()?),
        other => return Err(format!("the cooked clip has the unknown tag {other}")),
    }
    let name = r.str()?;
    let length = r.f32()?;
    if !length.is_finite() || length < 0.0 {
        return Err(format!("the cooked clip `{name}` has the length {length}"));
    }
    let mut tracks = Vec::new();
    for _ in 0..r.len()? {
        let bone = r.str()?;
        let mut rotations = Vec::new();
        for _ in 0..r.len()? {
            let b = r.take(8)?;
            let x = |i: usize| i16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
            rotations.push(dequantize([x(0), x(1), x(2), x(3)]));
        }
        let mut translations = Vec::new();
        for _ in 0..r.len()? {
            translations.push(Vec3::new(r.f32()?, r.f32()?, r.f32()?));
        }
        tracks.push(Track {
            bone,
            rotations,
            translations,
        });
    }
    if r.at != bytes.len() {
        return Err(format!("the cooked clip `{name}` has trailing bytes"));
    }
    Ok(Clip {
        name: name.into(),
        length,
        tracks,
    })
}

struct Writer(Vec<u8>);

impl Writer {
    fn len(&mut self, n: usize) {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        self.0.extend_from_slice(&n.to_le_bytes());
    }
    fn f32(&mut self, x: f32) {
        self.0.extend_from_slice(&x.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        self.len(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let end = end.ok_or("the cooked clip ends early")?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn len(&mut self) -> Result<usize, String> {
        Ok(self.u32()? as usize)
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn str(&mut self) -> Result<String, String> {
        let n = self.len()?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "a cooked name isn't UTF-8".into())
    }
}

/// `clip` cooked as the clip sub-asset `path`, as the cooker writes it, with its rotations
/// quantized.
#[cfg(test)]
pub(crate) fn cooked(path: &str, clip: &Clip) -> mudwright_assets::CookedAsset {
    mudwright_assets::CookedAsset {
        id: AssetRef::parse(path)
            .map(|r| r.id())
            .unwrap_or_else(|e| panic!("{path}: {e}")),
        name: path.to_owned(),
        kind: mudwright_assets::KindId::of(CLIP_KIND),
        parts: vec![encode(path, clip.length, &clip.tracks)],
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: false,
    }
}
