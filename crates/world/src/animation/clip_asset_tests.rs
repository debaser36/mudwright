//! The clip asset kind: glTF animations cooked to clips, and a failed clip played as the
//! placeholder.

use std::sync::Arc;

use mudwright_assets::{
    AssetRef, AssetState, Assets, Blocks, CookReport, Cooker, KindRegistry, LogicalPath,
    OwningHandle, PackageStack, Priority, step2,
};
use mudwright_core::WorkerPool;
use mudwright_core::math::{Quat, Vec3};
use mudwright_physics::MovementIntent;
use mudwright_render::BonePose;
use serde_json::{Value, json};

use super::system_tests::{SKIN, character, floor, sim, tick};
use super::tests::humanoid;
use super::*;
use crate::testkit::{Dir, logs};

/// An animation channel to build: the node, the path, the interpolation, the keyframe times,
/// and the values.
type Channel<'a> = (usize, &'a str, &'a str, &'a [f32], &'a [f32]);

/// Builds GLB test files: accessors go into the one binary chunk.
struct Builder {
    json: Value,
    bin: Vec<u8>,
}

impl Builder {
    /// The test skeleton's spine: `pelvis`, `spine`, and `head`, as the 1.6 m humanoid has
    /// them, with no mesh.
    fn spine() -> Self {
        let mut b = Self {
            json: json!({
                "asset": {"version": "2.0"},
                "scene": 0,
                "scenes": [{"nodes": [0]}],
                "nodes": [
                    {"name": "pelvis", "translation": [0.0, 0.848, 0.0], "children": [1]},
                    {"name": "spine", "translation": [0.0, 0.24, 0.0], "children": [2]},
                    {"name": "head", "translation": [0.0, 0.4, 0.0]},
                ],
                "animations": [], "accessors": [], "bufferViews": [],
            }),
            bin: Vec::new(),
        };
        b.json["nodes"][2]["rotation"] = json!([0.0, 0.0, 0.0, 1.0]);
        b
    }

    fn floats(&mut self, data: &[f32], ty: &str) -> usize {
        let comps = match ty {
            "SCALAR" => 1,
            "VEC3" => 3,
            _ => 4,
        };
        let view = self.json["bufferViews"].as_array().unwrap().len();
        self.json["bufferViews"]
            .as_array_mut()
            .unwrap()
            .push(json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": data.len() * 4}));
        self.bin.extend(data.iter().flat_map(|x| x.to_le_bytes()));
        let accessors = self.json["accessors"].as_array_mut().unwrap();
        accessors.push(json!({
            "bufferView": view, "componentType": 5126, "type": ty, "count": data.len() / comps,
        }));
        accessors.len() - 1
    }

    /// Adds an animation; each channel animates node `node`'s `path` with `values` at `times`.
    fn animation(&mut self, name: &str, channels: &[Channel<'_>]) {
        let (mut samplers, mut targets) = (Vec::new(), Vec::new());
        for &(node, path, interpolation, times, values) in channels {
            let ty = if path == "rotation" { "VEC4" } else { "VEC3" };
            let input = self.floats(times, "SCALAR");
            let output = self.floats(values, ty);
            targets
                .push(json!({"sampler": samplers.len(), "target": {"node": node, "path": path}}));
            samplers
                .push(json!({"input": input, "output": output, "interpolation": interpolation}));
        }
        let mut a = json!({"samplers": samplers, "channels": targets});
        if !name.is_empty() {
            a["name"] = json!(name);
        }
        self.json["animations"].as_array_mut().unwrap().push(a);
    }

    fn glb(&self) -> Vec<u8> {
        let mut j = self.json.clone();
        j["buffers"] = json!([{"byteLength": self.bin.len()}]);
        let mut text = serde_json::to_vec(&j).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut out = b"glTF".to_vec();
        out.extend(2u32.to_le_bytes());
        out.extend(((12 + 8 + text.len() + 8 + self.bin.len()) as u32).to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(0x4E4F_534Au32.to_le_bytes());
        out.extend(text);
        out.extend((self.bin.len() as u32).to_le_bytes());
        out.extend(0x004E_4942u32.to_le_bytes());
        out.extend(&self.bin);
        out
    }
}

/// A rotation about X by `deg` degrees, as glTF's `[x, y, z, w]`.
fn about_x(deg: f32) -> [f32; 4] {
    Quat::from_rotation_x(deg.to_radians()).to_array()
}

/// The orc's animations: `Armature|Idle`, 1 s, its spine turning 20° about X and back, its
/// pelvis moving 0.5 m along −Z, and its head held; `Step`, the spine stepping to 30° at
/// 0.5 s; `Cubic`, the pelvis easing 1 m along X with flat tangents; an unnamed one; and
/// `walk`, whose spine has 3 times and 2 rotations.
fn orc() -> Builder {
    let mut b = Builder::spine();
    let spine: Vec<f32> = [0.0, 20.0, 0.0].into_iter().flat_map(about_x).collect();
    let head: Vec<f32> = [0.0, 0.0].into_iter().flat_map(about_x).collect();
    b.animation(
        "Armature|Idle",
        &[
            (1, "rotation", "LINEAR", &[0.0, 0.5, 1.0], &spine),
            (2, "rotation", "LINEAR", &[0.0, 1.0], &head),
            (
                0,
                "translation",
                "LINEAR",
                &[0.0, 1.0],
                &[0.0, 0.848, 0.0, 0.0, 0.848, -0.5],
            ),
        ],
    );
    let step: Vec<f32> = [0.0, 30.0].into_iter().flat_map(about_x).collect();
    b.animation("Step", &[(1, "rotation", "STEP", &[0.0, 0.5], &step)]);
    let zero = [0.0; 3];
    let cubic: Vec<f32> = [zero, zero, zero, zero, [1.0, 0.0, 0.0], zero].concat();
    b.animation(
        "Cubic",
        &[(0, "translation", "CUBICSPLINE", &[0.0, 1.0], &cubic)],
    );
    b.animation("", &[(1, "rotation", "LINEAR", &[0.0, 1.0], &head)]);
    let short: Vec<f32> = [0.0, 10.0].into_iter().flat_map(about_x).collect();
    b.animation(
        "walk",
        &[(1, "rotation", "LINEAR", &[0.0, 0.5, 1.0], &short)],
    );
    b
}

/// Render's mesh, material, and texture kinds, physics' collision kind, and the clip kind,
/// as a game registers them.
fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::new();
    kinds.register(mudwright_render::texture_kind());
    kinds.register(mudwright_render::mesh_kind());
    kinds.register(mudwright_render::material_kind());
    kinds.register(mudwright_physics::collision_kind());
    kinds.register(clip_kind());
    kinds
}

/// A content root holding `models/orc.glb` from `b`.
fn source(b: &Builder) -> Dir {
    let src = Dir::new();
    std::fs::create_dir_all(src.0.join("models")).unwrap();
    std::fs::write(src.0.join("models/orc.glb"), b.glb()).unwrap();
    src
}

fn cook(src: &Dir) -> CookReport {
    Cooker::new(&kinds(), &src.0).cook_all()
}

/// The cooked clip `name` of `models/orc`, through the kind's load function.
fn cooked_clip(report: &CookReport, name: &str) -> Result<Clip, String> {
    let orc = &report.results[&LogicalPath::new("models/orc").unwrap()];
    let asset = orc.assets.iter().find(|a| a.name == name).unwrap();
    let kinds = kinds();
    let kind = kinds.by_id(asset.kind).unwrap();
    assert_eq!(kind.name, CLIP_KIND, "{name}");
    let load = kind.load.clone().unwrap();
    let value = load(0, Blocks::from(asset.parts[0].clone()))?;
    Ok((*value.downcast::<Clip>().unwrap()).clone())
}

fn rotation(clip: &Clip, bone: &str, k: usize) -> Quat {
    let track = clip.tracks.iter().find(|t| t.bone == bone).unwrap();
    track.rotations[k]
}

fn angle_x(q: Quat) -> f32 {
    let (axis, angle) = q.to_axis_angle();
    (angle * axis.x.signum()).to_degrees()
}

#[test]
fn a_gltf_animation_cooks_to_a_clip_at_30_hz_with_constant_tracks_stored_once() {
    let src = source(&orc());
    let report = cook(&src);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let idle = cooked_clip(&report, "models/orc#armature_idle").unwrap();
    assert_eq!(&*idle.name, "models/orc#armature_idle");
    assert_eq!(idle.length, 1.0);
    // 30 samples a second, from the first time to the last.
    let spine = idle.tracks.iter().find(|t| t.bone == "spine").unwrap();
    assert_eq!(spine.rotations.len(), 31);
    assert!(spine.translations.is_empty());
    for (k, deg) in [
        (0, 0.0),
        (7, 20.0 * 7.0 / 15.0),
        (15, 20.0),
        (24, 20.0 * 6.0 / 15.0),
    ] {
        let got = angle_x(rotation(&idle, "spine", k));
        assert!((got - deg).abs() < 0.01, "sample {k}: {got}° for {deg}°");
    }
    // The held head is one sample.
    let head = idle.tracks.iter().find(|t| t.bone == "head").unwrap();
    assert_eq!(head.rotations, vec![Quat::IDENTITY]);
    // The pelvis moves at its rest rotation.
    let pelvis = idle.tracks.iter().find(|t| t.bone == "pelvis").unwrap();
    assert_eq!(pelvis.rotations, vec![Quat::IDENTITY]);
    assert_eq!(pelvis.translations.len(), 31);
    for k in [0, 10, 30] {
        let want = Vec3::new(0.0, 0.848, -0.5 * k as f32 / 30.0);
        assert!(pelvis.translations[k].distance(want) < 1.0e-5, "{k}");
    }
    // A step holds its keyframe until the next.
    let step = cooked_clip(&report, "models/orc#step").unwrap();
    assert_eq!(step.length, 0.5);
    assert!(angle_x(rotation(&step, "spine", 14)).abs() < 0.01);
    assert!((angle_x(rotation(&step, "spine", 15)) - 30.0).abs() < 0.01);
    // A cubic spline with flat tangents eases: 3u² − 2u³.
    let cubic = cooked_clip(&report, "models/orc#cubic").unwrap();
    let x = |k: usize| cubic.tracks[0].translations[k].x;
    for (k, want) in [(0, 0.0), (15, 0.5), (30, 1.0), (6, 0.104)] {
        assert!((x(k) - want).abs() < 1.0e-3, "sample {k}: {}", x(k));
    }
    // The unnamed animation isn't cooked, with a warning: 4 of the 5 are clips.
    let orc = &report.results[&LogicalPath::new("models/orc").unwrap()];
    assert_eq!(
        orc.assets
            .iter()
            .filter(|a| a.kind == mudwright_assets::KindId::of(CLIP_KIND))
            .count(),
        4
    );
    assert!(
        orc.warnings
            .iter()
            .any(|w| w.contains("animation 3 has no name")),
        "{:?}",
        orc.warnings
    );
}

// req: ENG-ANIM-019
#[test]
fn an_animation_longer_than_10_minutes_is_invalid_naming_its_file_and_sub_asset() {
    let mut b = Builder::spine();
    let held: Vec<f32> = [0.0, 10.0].into_iter().flat_map(about_x).collect();
    b.animation("Idle", &[(1, "rotation", "LINEAR", &[0.0, 1.0], &held)]);
    b.animation(
        "Endless",
        &[(1, "rotation", "LINEAR", &[0.0, 1.0e6], &held)],
    );
    b.animation("Long", &[(1, "rotation", "LINEAR", &[0.0, 600.0], &held)]);
    let report = cook(&source(&b));
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let error = cooked_clip(&report, "models/orc#endless").unwrap_err();
    for part in ["models/orc.glb", "models/orc#endless", "600 s"] {
        assert!(error.contains(part), "{error}");
    }
    let orc = &report.results[&LogicalPath::new("models/orc").unwrap()];
    let warned = |w: &&String| w.contains("models/orc#endless");
    assert_eq!(
        orc.warnings.iter().filter(warned).count(),
        1,
        "{:?}",
        orc.warnings
    );
    // The file's other clips cook, one of exactly 10 minutes among them.
    assert_eq!(cooked_clip(&report, "models/orc#idle").unwrap().length, 1.0);
    let long = cooked_clip(&report, "models/orc#long").unwrap();
    assert_eq!(long.length, 600.0);
    assert_eq!(long.tracks[0].rotations.len(), 18_001);
}

// req: ENG-ASSET-032
#[test]
fn two_animations_named_idle_and_idle_fail_the_cook_naming_the_file_and_both_names() {
    let mut b = Builder::spine();
    let held: Vec<f32> = [0.0, 0.0].into_iter().flat_map(about_x).collect();
    b.animation("Idle", &[(1, "rotation", "LINEAR", &[0.0, 1.0], &held)]);
    b.animation("idle", &[(1, "rotation", "LINEAR", &[0.0, 1.0], &held)]);
    let report = cook(&source(&b));
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.contains("models/orc.glb") && e.contains("`Idle`") && e.contains("`idle`")),
        "{:?}",
        report.errors
    );
}

/// A development runtime over `src`, with `paths` requested and loaded.
fn load(src: &Dir, paths: &[&str]) -> (Assets, Vec<OwningHandle>) {
    let cache = src.0.join("cache");
    let mut assets = Assets::with_sources(
        Arc::new(kinds()),
        Arc::new(PackageStack::new()),
        &src.0,
        &cache,
        4,
    );
    let handles: Vec<OwningHandle> = paths
        .iter()
        .map(|p| assets.request(&AssetRef::parse(p).unwrap(), Priority::Urgent))
        .collect();
    let mut pool = WorkerPool::with_logical_cores(4);
    for _ in 0..10_000 {
        step2(&mut pool, &mut assets);
        if handles
            .iter()
            .all(|h| assets.state(h.id()) != AssetState::Loading)
        {
            break;
        }
        pool.wait_for_results(1);
    }
    (assets, handles)
}

// req: ENG-ASSET-054
#[test]
fn an_animation_named_armature_idle_cooks_and_loads_as_armature_idle() {
    let src = source(&orc());
    let (assets, handles) = load(&src, &["models/orc#armature_idle"]);
    assert_eq!(assets.state(handles[0].id()), AssetState::Ready);
    assert!(assets.error(handles[0].id()).is_none());
    let idle = loaded_clip(&assets, "models/orc#armature_idle");
    assert_eq!(&*idle.name, "models/orc#armature_idle");
    assert_eq!(idle.tracks.len(), 3);
}

/// The clip `models/orc#walk` as a game's clip set gets it: its animation is invalid, so its
/// load fails and the placeholder stands in. Returns the runtime, which holds it.
pub(super) fn failed_walk() -> (Assets, Vec<OwningHandle>, Arc<Clip>) {
    let src = source(&orc());
    let (assets, handles) = load(&src, &["models/orc#walk", "models/orc#armature_idle"]);
    let walk = loaded_clip(&assets, "models/orc#walk");
    (assets, handles, walk)
}

// req: ENG-ANIM-019
#[test]
fn a_corrupt_walk_clip_plays_as_the_bind_pose_with_one_error_naming_its_file_and_sub_asset() {
    logs::start();
    let (assets, handles, walk) = failed_walk();
    // The file's other clips cook and load; the walk loads as the placeholder.
    assert_eq!(assets.state(handles[0].id()), AssetState::Ready);
    assert_eq!(*walk, Clip::placeholder("models/orc#walk"));
    let idle = loaded_clip(&assets, "models/orc#armature_idle");
    assert_eq!(idle.tracks.len(), 3);
    let named = |e: &&String| e.contains("models/orc.glb") && e.contains("models/orc#walk");
    let errors = logs::at(log::Level::Error);
    assert_eq!(errors.iter().filter(named).count(), 1, "{errors:?}");

    // A character walking at 1.4 m/s on it stands in its bind pose.
    let mut walking = CueClip::looping(walk);
    walking.speed = Some(1.4);
    let set = ClipSet::new("orc", "humanoid.glb")
        .with("idle", CueClip::looping(idle))
        .with("walk", walking);
    let (mut world, mut schedule) = sim(floor, set, |_, _| {});
    let skeleton = humanoid("humanoid.glb", 1.6);
    let bind: Vec<BonePose> = skeleton.bones.iter().map(BonePose::bind).collect();
    let p = character(&mut world, "orc", skeleton, Vec3::new(0.0, SKIN, 0.0));
    world.insert(
        p,
        MovementIntent {
            velocity: Vec3::new(0.0, 0.0, -1.4),
            ..MovementIntent::default()
        },
    );
    for t in 0..120 {
        tick(&mut world, &mut schedule);
        if t < 30 {
            continue;
        }
        let animator = world.get::<Animator>(p).unwrap();
        assert_eq!(&*animator.requested(Layer::Base)[0].0, "walk", "tick {t}");
        let pose = &world.get::<TickPose>(p).unwrap().0.current;
        for (got, want) in pose.iter().zip(&bind) {
            assert!(
                got.rotation.angle_between(want.rotation) < 1.0e-5
                    && got.translation.distance(want.translation) < 1.0e-5,
                "tick {t}: {got:?} for {want:?}"
            );
        }
    }
    let errors = logs::at(log::Level::Error);
    assert_eq!(errors.iter().filter(named).count(), 1, "{errors:?}");
}
