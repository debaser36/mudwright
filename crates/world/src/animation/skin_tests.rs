//! Skinned meshes in the world layer: a character takes its skeleton from its mesh, and a
//! skinned worn item is drawn with its carrier's skeleton and poses, through the world's
//! models and render-extract to render's prepared frame.

use std::f32::consts::TAU;

use mudwright_assets::{AssetRef, CookedAsset, KindId, step2};
use mudwright_core::math::{Quat, Vec2, Vec3};
use mudwright_ecs::{Entity, PreviousTransform, WorldTransform, add_transform_propagation};
use mudwright_physics::{Layers, MovementIntent, PhysicsWorld};
use mudwright_render::{
    Bone, GraphicsSettings, Level, MeshData, MeshNode, Prepared, Preset, Primitive, Scene, Vertex,
    bone_globals, skin_matrices, skin_vertex,
};

use super::system_tests::{SKIN, TICK, clip, floor};
use super::tests::humanoid;
use super::*;
use crate::extract::{Extracted, add_extract_systems, affine, interpolate};
use crate::items::Carrier;
use crate::models::{ModelAsset, Models};
use crate::npc::tests::Sim;
use crate::physics::register_physics;
use crate::stream::Resolved;
use crate::testkit::place;

const ITEMS: &str = r#"[[slot]]
id = "torso"
name = "Torso"

[[slot]]
id = "head"
name = "Head"

[[slot]]
id = "back"
name = "Back"

[[item]]
id = "coat"
name = "Coat"
mesh = "items/coat"
worn_mesh = "items/coat_worn"
slots = ["torso"]

[[item]]
id = "helmet"
name = "Helmet"
mesh = "items/helmet"
worn_mesh = "items/helmet_worn"
slots = ["head"]

[[item]]
id = "plate"
name = "Plate"
mesh = "items/plate"
slots = ["back"]

"#;

/// The test character's mesh.
pub(super) const BODY: &str = "bodies/walker";
/// The coat's bones, a part of the character's in another order.
const COAT_BONES: [&str; 6] = ["arm_r", "spine", "thigh_l", "pelvis", "arm_l", "thigh_r"];
/// The player's persistent ID.
const PLAYER: u64 = 1;
/// The frame time at 144 fps.
pub(super) const FRAME: f32 = 1.0 / 144.0;

/// The test character's bones: the 1.6 m humanoid's, with its bind pose's inverse bind
/// matrices.
pub(super) fn bones() -> Vec<Bone> {
    let mut bones = humanoid(BODY, 1.6).bones.to_vec();
    let bind = bone_globals(&bones, &[]);
    for (b, g) in bones.iter_mut().zip(&bind) {
        b.inverse_bind = g.inverse();
    }
    bones
}

fn index_of(bones: &[Bone], name: &str) -> u16 {
    let i = bones.iter().position(|b| b.name == name).unwrap();
    u16::try_from(i).unwrap()
}

/// A worn mesh's bones: the character's of these names, flat, with their inverse binds, and
/// those it lacks at its origin.
fn worn_bones(names: &[&str]) -> Vec<Bone> {
    let character = bones();
    names
        .iter()
        .map(|&name| {
            let like = character.iter().find(|b| b.name == name);
            Bone {
                name: name.to_owned(),
                parent: None,
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                inverse_bind: like.map_or(Default::default(), |b| b.inverse_bind),
            }
        })
        .collect()
}

/// A small triangle at `at`, each corner weighted to `joints` by `weights`.
fn triangle(at: Vec3, joints: [u16; 4], weights: [f32; 4]) -> [Vertex; 3] {
    [Vec3::ZERO, Vec3::X, Vec3::Y].map(|d| Vertex {
        position: at + d * 0.05,
        normal: Vec3::Z,
        uv: Vec2::ZERO,
        joints,
        weights,
        sway: 0.0,
    })
}

/// The coat: a triangle between each of its bones and the next, 0.1 m in front, weighted 0.7
/// to the one and 0.3 to the other.
fn coat_vertices() -> Vec<Vertex> {
    let character = bones();
    let bind = bone_globals(&character, &[]);
    let at = |name: &str| {
        bind[usize::from(index_of(&character, name))]
            .w_axis
            .truncate()
    };
    (0..COAT_BONES.len())
        .flat_map(|j| {
            let k = (j + 1) % COAT_BONES.len();
            let p = at(COAT_BONES[j]).lerp(at(COAT_BONES[k]), 0.3) + Vec3::Z * 0.1;
            let joints = [j, k, 0, 0].map(|i| u16::try_from(i).unwrap());
            triangle(p, joints, [0.7, 0.3, 0.0, 0.0])
        })
        .collect()
}

/// A cooked skinned mesh of one primitive whose vertices form triangles in order.
pub(super) fn skinned(name: &str, bones: Vec<Bone>, vertices: Vec<Vertex>) -> CookedAsset {
    let points = vertices.iter().map(|v| v.position);
    let bounds_min = points.clone().fold(Vec3::INFINITY, Vec3::min);
    let bounds_max = points.fold(Vec3::NEG_INFINITY, Vec3::max);
    let count = u32::try_from(vertices.len()).unwrap();
    let data = MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "body".to_owned(),
            node: 0,
            skinned: true,
            material: None,
            levels: vec![Level {
                vertices,
                indices: (0..count).collect(),
            }],
        }],
        bones,
        bounds_min,
        bounds_max,
        uv_density: 1.0,
        ..MeshData::default()
    };
    CookedAsset {
        id: AssetRef::parse(name).unwrap().id(),
        name: name.to_owned(),
        kind: KindId::of("mesh"),
        parts: vec![data.encode()],
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: true,
    }
}

/// The character's body, a triangle at each bone weighted to it; the coat; and a helmet rigged
/// with a `tail` bone that the character lacks.
fn assets() -> Vec<CookedAsset> {
    let character = bones();
    let bind = bone_globals(&character, &[]);
    let body = (0..character.len())
        .flat_map(|i| {
            let joint = u16::try_from(i).unwrap();
            triangle(
                bind[i].w_axis.truncate(),
                [joint, 0, 0, 0],
                [1.0, 0.0, 0.0, 0.0],
            )
        })
        .collect();
    let head = bind[usize::from(index_of(&character, "head"))]
        .w_axis
        .truncate();
    let helmet = triangle(head, [0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0]).to_vec();
    vec![
        skinned(BODY, character, body),
        skinned("items/coat_worn", worn_bones(&COAT_BONES), coat_vertices()),
        skinned("items/helmet_worn", worn_bones(&["head", "tail"]), helmet),
    ]
}

/// `idle`, and `walk`: a looping 1 s cycle whose pelvis sways and bobs, whose spine turns
/// against it, and whose arms and thighs swing.
fn set() -> ClipSet {
    let idle = clip("idle", 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let swinging = ["pelvis", "spine", "arm_l", "arm_r", "thigh_l", "thigh_r"];
    let walk = clip("walk", 1.0, &swinging, |bone, u| {
        let s = (u * TAU).sin();
        match bone {
            "pelvis" => (
                Quat::from_rotation_y(0.2 * s),
                Some(Vec3::new(0.0, 0.848 + 0.03 * (2.0 * u * TAU).sin(), 0.0)),
            ),
            "spine" => (Quat::from_rotation_y(-0.15 * s), None),
            "arm_l" | "thigh_r" => (Quat::from_rotation_x(0.6 * s), None),
            _ => (Quat::from_rotation_x(-0.6 * s), None),
        }
    });
    ClipSet::new("walker", BODY)
        .with("idle", CueClip::looping(idle))
        .with("walk", CueClip::looping(walk))
}

/// A test character walking over a floor, with the world layer's models and render-extract,
/// run frame by frame at 144 fps with 60 ticks per second.
pub(super) struct Walker {
    pub(super) s: Sim,
    pub(super) models: Models,
    pub(super) p: Entity,
    ticks: u32,
    pub(super) time: f32,
    next_id: u64,
}

impl Walker {
    /// The character with the coat's test assets, walking at 1.4 m/s.
    fn new() -> Self {
        Self::with(assets(), 1.4)
    }

    /// The character with the meshes of `assets`, its body among them, walking at `speed`
    /// meters per second along -z.
    pub(super) fn with(assets: Vec<CookedAsset>, speed: f32) -> Self {
        let content = format!(
            "{ITEMS}{}",
            place("yard", 0.0, "load_distance = 50\n", "", "tex/other")
        );
        let mut s = Sim::with_assets(
            &content,
            |w, b| {
                let mut p = PhysicsWorld::new(Layers::new(), TICK);
                floor(&mut p);
                register_physics(w, b, p);
                register_animation(w, b);
                add_transform_propagation(b);
                add_extract_systems(b);
            },
            Some(assets),
        );
        s.f.update(0.0);
        s.f.settle();
        let p = s.player(Vec3::new(0.0, SKIN, 0.0));
        s.f.world.insert(p, Carrier {});
        s.f.world.insert(p, Animator::new("walker"));
        s.f.world
            .insert(p, ModelAsset(AssetRef::parse(BODY).unwrap()));
        s.f.world.insert(
            p,
            MovementIntent {
                velocity: Vec3::new(0.0, 0.0, -speed),
                ..MovementIntent::default()
            },
        );
        s.f.world.resource_mut::<Animation>().insert_clip_set(set());
        s.f.world.resource_mut::<Scene>().rendered = true;
        Self {
            s,
            models: Models::new(),
            p,
            ticks: 0,
            time: 0.0,
            next_id: 1_000,
        }
    }

    /// Gives the player one of an item entry and equips it in `slot`.
    fn equip(&mut self, item: &str, slot: &str) -> u64 {
        let mut id = self.next_id;
        let mut ids = || {
            id += 1;
            id
        };
        let stack = self
            .s
            .f
            .streaming
            .give(&mut self.s.f.world, &mut ids, PLAYER, item, 1)
            .unwrap()[0];
        self.next_id = id;
        self.s
            .f
            .streaming
            .equip(&mut self.s.f.world, stack, slot)
            .unwrap();
        stack
    }

    fn live(&self, id: u64) -> Entity {
        match self.s.f.streaming.resolve(id) {
            Resolved::Live(e) => e,
            other => panic!("{id:#x}: {other:?}"),
        }
    }

    /// One frame: step 2's model work, the ticks its time adds up to, then render-extract at
    /// the frame's interpolation factor, which it returns.
    pub(super) fn frame(&mut self) -> f32 {
        let s = &mut self.s;
        step2(&mut s.f.pool, &mut s.f.assets);
        self.models
            .step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
        self.time += FRAME;
        while (self.ticks + 1) as f32 * TICK <= self.time {
            s.f.world.copy_previous_transforms();
            s.tick();
            self.ticks += 1;
        }
        let alpha = ((self.time - self.ticks as f32 * TICK) / TICK).clamp(0.0, 1.0);
        s.f.world.resource_mut::<Scene>().interpolation = alpha;
        s.frame(FRAME);
        alpha
    }

    /// Frames until no load is pending.
    pub(super) fn settle(&mut self) {
        for _ in 0..10_000 {
            self.frame();
            if self.s.f.pool.pending() == 0 && self.models.pending_loads() == 0 {
                self.frame();
                return;
            }
            if self.s.f.pool.pending() > 0 {
                self.s.f.pool.wait_for_results(1);
            }
        }
        panic!("loads never settled");
    }

    /// The character's world transform as this frame draws it.
    pub(super) fn drawn(&self, alpha: f32) -> mudwright_ecs::Transform {
        let world = &self.s.f.world;
        let current = world.get::<WorldTransform>(self.p).unwrap().get();
        let previous = world.get::<PreviousTransform>(self.p).unwrap().get();
        interpolate(&previous, &current, alpha)
    }

    /// Prepares the frame with the camera 4 m behind the character.
    fn prepare(&self) -> Prepared {
        let at = self.drawn(0.0).translation;
        let mut scene = self.s.f.world.resource_mut::<Scene>();
        scene.camera.position = at + Vec3::new(0.0, 1.0, 4.0);
        scene.prepare(
            16.0 / 9.0,
            &GraphicsSettings::preset_values(Preset::High, false),
        )
    }

    fn instance(&self, e: Entity) -> Option<mudwright_render::InstanceHandle> {
        self.s.f.world.resource::<Extracted>().instance(e)
    }
}

/// Whether a frame draws an instance in any pass.
fn draws(prepared: &Prepared, h: mudwright_render::InstanceHandle) -> bool {
    prepared.main.iter().any(|d| d.instance == h)
        || prepared
            .cascades
            .iter()
            .any(|c| c.draws.iter().any(|d| d.instance == h))
        || prepared.skinned.iter().any(|s| s.instance == h)
}

// req: ENG-REN-028
#[test]
fn a_coat_on_a_walking_character_stays_within_1_mm_of_its_blended_pose_in_every_frame() {
    let mut k = Walker::new();
    let coat = k.equip("coat", "torso");
    k.settle();
    let e = k.live(coat);
    let world = &k.s.f.world;
    // The character's skeleton and the coat's worn mesh come from their meshes.
    let character = bones();
    assert_eq!(
        *world.get::<AnimatedSkeleton>(k.p).unwrap().0.bones,
        *character
    );
    assert_eq!(
        world.get::<ModelAsset>(e).unwrap().0,
        AssetRef::parse("items/coat_worn").unwrap()
    );
    assert!(world.has::<OnCarrier>(e));
    let body = k.instance(k.p).expect("the character is drawn");
    let worn = k.instance(e).expect("the coat is drawn");
    // Into the walk, past its crossfade.
    for _ in 0..144 {
        k.frame();
    }
    let vertices = coat_vertices();
    let coat_bones = worn_bones(&COAT_BONES);
    let as_character: Vec<Vertex> = vertices
        .iter()
        .map(|v| Vertex {
            joints: v
                .joints
                .map(|j| index_of(&character, COAT_BONES[usize::from(j)])),
            ..*v
        })
        .collect();
    let start = k.drawn(0.0).translation;
    let mut worst: f32 = 0.0;
    let mut travel: f32 = 0.0;
    let mut last: Option<Vec3> = None;
    // 2 s of frames at 144 fps.
    for frame in 0..288 {
        let alpha = k.frame();
        let prepared = k.prepare();
        let world = &k.s.f.world;
        let scene = world.resource::<Scene>();
        // The coat as render deforms it: with its wearer's skeleton and blended poses.
        let skin = prepared
            .skinned
            .iter()
            .find(|s| s.instance == worn)
            .unwrap_or_else(|| panic!("frame {frame}: the coat isn't deformed"));
        assert_eq!(skin.skeleton, body);
        let poses = scene.poses(body).unwrap().blended(prepared.interpolation);
        let drawn_skin = skin_matrices(
            &bone_globals(&character, &poses),
            &coat_bones,
            skin.bones.as_deref(),
        );
        let placed = scene.instance(worn).unwrap().transform;
        // Where skinning it as part of the character with its blended pose puts it.
        let pose = world.get::<TickPose>(k.p).unwrap().0.blended(alpha);
        let character_skin = skin_matrices(&bone_globals(&character, &pose), &character, None);
        let carrier = affine(&k.drawn(alpha));
        for (v, c) in vertices.iter().zip(&as_character) {
            let got = placed.transform_point3(skin_vertex(v, &drawn_skin).0);
            let want = carrier.transform_point3(skin_vertex(c, &character_skin).0);
            worst = worst.max(got.distance(want));
        }
        // The sleeve's tip, relative to the character, swings with the arm.
        let tip = skin_vertex(&as_character[0], &character_skin).0;
        travel += last.map_or(0.0, |l| l.distance(tip));
        last = Some(tip);
    }
    assert!(worst < 1.0e-3, "a coat vertex strays {worst} m");
    assert!(travel > 0.5, "the walk swings the sleeve {travel} m");
    let walked = start.distance(k.drawn(0.0).translation);
    assert!(walked > 2.5, "the character walks {walked} m");

    // Unequipped, the coat is carried: it isn't drawn from that frame, and shows its own mesh.
    let streaming = &mut k.s.f.streaming;
    streaming.unequip(&mut k.s.f.world, coat);
    k.s.tick();
    k.s.frame(FRAME);
    assert_eq!(k.instance(e), None);
    assert_eq!(
        k.s.f.world.get::<ModelAsset>(e).unwrap().0,
        AssetRef::parse("items/coat").unwrap()
    );
}

// req: ENG-REN-047
#[test]
fn a_helmet_rigged_with_a_bone_the_character_lacks_isnt_drawn_and_one_error_names_both() {
    let mut k = Walker::new();
    let helmet = k.equip("helmet", "head");
    k.settle();
    let e = k.live(helmet);
    let worn = k
        .instance(e)
        .expect("the helmet's instance wears the character");
    let mut errors = Vec::new();
    for _ in 0..30 {
        k.frame();
        let prepared = k.prepare();
        assert!(!draws(&prepared, worn), "the helmet is drawn");
        errors.extend(prepared.errors);
    }
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("items/helmet_worn") && errors[0].contains("\"tail\""),
        "{}",
        errors[0]
    );
}

#[test]
fn a_rigid_item_in_a_slot_without_a_socket_isnt_shown_once_its_mesh_is_known() {
    let mut k = Walker::new();
    let plate = k.equip("plate", "back");
    k.settle();
    let e = k.live(plate);
    let world = &k.s.f.world;
    assert!(!world.has::<Attached>(e));
    assert!(!world.has::<OnCarrier>(e));
    assert_eq!(k.instance(e), None);
    // It stays unshown, its mesh released, rather than loading it again.
    for _ in 0..30 {
        k.frame();
        assert!(!k.s.f.world.has::<Attached>(e));
        assert_eq!(k.instance(e), None);
    }
    assert_eq!(k.models.pending_loads(), 0);
}
