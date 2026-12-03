use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_content::{LogicRegistry, Validated};
use mudwright_core::math::{Mat4, Quat, Vec3};
use mudwright_ecs::World;
use mudwright_render::{Bone, Level, MeshData, Primitive, Socket};

use super::*;
use crate::bounds::Aabb;
use crate::place::BoundsSource;

fn world() -> World {
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    world.end_startup();
    world
}

/// A skeleton of `bones`, each the child of the one before, 0.3 m above it.
fn mesh(bones: &[&str], sockets: &[(&str, &str)], parts: &[&str]) -> MeshData {
    MeshData {
        bones: bones
            .iter()
            .enumerate()
            .map(|(i, name)| Bone {
                name: (*name).to_owned(),
                parent: i.checked_sub(1).map(|p| p as u16),
                translation: Vec3::new(0.0, if i == 0 { 1.0 } else { 0.3 }, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                inverse_bind: Mat4::IDENTITY,
            })
            .collect(),
        sockets: sockets
            .iter()
            .map(|(name, bone)| Socket {
                name: (*name).to_owned(),
                bone: (*bone).to_owned(),
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            })
            .collect(),
        primitives: parts
            .iter()
            .map(|name| Primitive {
                name: (*name).to_owned(),
                node: 0,
                skinned: true,
                material: None,
                levels: vec![Level::default()],
            })
            .collect(),
        ..MeshData::default()
    }
}

/// A clip with a track per bone.
fn clip(name: &str, bones: &[&str]) -> Clip {
    Clip {
        name: name.into(),
        length: 1.0,
        tracks: bones
            .iter()
            .map(|bone| Track {
                bone: (*bone).to_owned(),
                rotations: vec![Quat::IDENTITY],
                translations: Vec::new(),
            })
            .collect(),
    }
}

/// What the cooker knows of the test meshes and clips.
struct Cooked {
    meshes: BTreeMap<&'static str, Arc<MeshData>>,
    clips: BTreeMap<&'static str, Arc<Clip>>,
}

impl Cooked {
    fn new() -> Self {
        let human = ["hips", "spine", "head", "hand_r"];
        let meshes = BTreeMap::from([
            (
                "bodies/human.glb",
                mesh(&human, &[("hip", "hips")], &["body", "forearms"]),
            ),
            // A quadruped that shares bones with the humanoid, but not its root.
            (
                "bodies/wolf.glb",
                mesh(&["pelvis", "spine", "head", "tail"], &[], &["body"]),
            ),
            // A bird with the humanoid's root, and no hands.
            ("bodies/bird.glb", mesh(&["hips", "wing_l"], &[], &["body"])),
        ]);
        let clips = BTreeMap::from([
            ("anims/human.glb#idle", clip("idle", &["hips", "spine"])),
            (
                "anims/human.glb#walk",
                clip("walk", &["hips", "spine", "head"]),
            ),
            ("anims/human.glb#wave", clip("wave", &["hand_r"])),
            ("anims/human.glb#tail_wag", clip("tail_wag", &["tail"])),
        ]);
        Self {
            meshes: meshes.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
            clips: clips.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
        }
    }
}

impl BoundsSource for Cooked {
    fn asset(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn mesh(&self, path: &str) -> Option<Arc<MeshData>> {
        self.meshes.get(path).cloned()
    }
    fn clip(&self, path: &str) -> Option<Arc<Clip>> {
        self.clips.get(path).cloned()
    }
}

fn validate(content: &str) -> Validated {
    let source = Arc::new(Cooked::new());
    crate::testkit::validate_with(&world(), content, &LogicRegistry::new(), source).0
}

fn errors(v: &Validated) -> Vec<String> {
    v.errors.iter().map(ToString::to_string).collect()
}

const HUMANOID: &str = "[[clip_set]]\nid = \"humanoid\"\nmesh = \"bodies/human.glb\"\ncues = { idle = { clip = \"anims/human.glb#idle\" }, walk = { clip = \"anims/human.glb#walk\" }, wave = { clip = \"anims/human.glb#wave\", loop = false } }\n\n";

fn character(id: &str, body: &str, set: &str) -> String {
    format!(
        "[[character]]\nid = \"{id}\"\nname = \"{id}\"\nbody = \"{body}\"\nclip_set = \"{set}\"\n\n"
    )
}

// req: ENG-ANIM-033
#[test]
fn the_cook_fails_on_a_character_whose_skeleton_its_clip_set_doesnt_fit() {
    // A humanoid set on a quadruped without the humanoid's root bone.
    let content = [
        HUMANOID.to_owned(),
        character("guard", "bodies/human.glb", "humanoid"),
        character("wolf", "bodies/wolf.glb", "humanoid"),
    ]
    .concat();
    let v = validate(&content);
    let errs = errors(&v);
    assert_eq!(errs.len(), 1, "{errs:?}");
    for part in [
        "entry `wolf`",
        "`humanoid`",
        "`hips`",
        "`anims/human.glb#idle`",
    ] {
        assert!(errs[0].contains(part), "{part}: {}", errs[0]);
    }

    // A skeleton with the root, but no bone a clip animates: that clip fails.
    let content = [
        HUMANOID.to_owned(),
        character("crow", "bodies/bird.glb", "humanoid"),
    ]
    .concat();
    let errs = errors(&validate(&content));
    assert_eq!(errs.len(), 1, "{errs:?}");
    for part in ["entry `crow`", "`humanoid`", "`anims/human.glb#wave`"] {
        assert!(errs[0].contains(part), "{part}: {}", errs[0]);
    }
    assert!(!errs[0].contains("#idle"), "{}", errs[0]);

    // The humanoid set alone, on its own skeleton, cooks.
    let content = [
        HUMANOID.to_owned(),
        character("guard", "bodies/human.glb", "humanoid"),
    ]
    .concat();
    let v = validate(&content);
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
}

#[test]
fn a_clip_that_fails_its_set_s_own_skeleton_is_reported_on_the_set_that_gives_it() {
    // The tail clip fails the humanoid skeleton. A set extending the humanoid one with the
    // same skeleton only refers to an invalid set; one with another skeleton is checked
    // against its own.
    let content = "[[clip_set]]\nid = \"humanoid\"\nmesh = \"bodies/human.glb\"\ncues = { idle = { clip = \"anims/human.glb#idle\" }, wag = { clip = \"anims/human.glb#tail_wag\" } }\n\n[[clip_set]]\nid = \"a_guard\"\nextends = \"humanoid\"\n\n";
    let errs = errors(&validate(content));
    assert_eq!(errs.len(), 2, "{errs:?}");
    for part in [
        "entry `humanoid`",
        "`anims/human.glb#tail_wag`",
        "shares no bones",
    ] {
        assert!(errs[0].contains(part), "{part}: {}", errs[0]);
    }
    assert!(
        errs[1].contains("entry `a_guard`") && errs[1].contains("which is invalid"),
        "{}",
        errs[1]
    );
    // The wolf's own set with the humanoid's clips fits only where they share bones.
    let content = "[[clip_set]]\nid = \"wolf\"\nmesh = \"bodies/wolf.glb\"\ncues = { idle = { clip = \"anims/human.glb#idle\" }, wave = { clip = \"anims/human.glb#wave\" } }\n\n";
    let errs = errors(&validate(content));
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(
        errs[0].contains("entry `wolf`") && errs[0].contains("`anims/human.glb#wave`"),
        "{}",
        errs[0]
    );
    assert!(!errs[0].contains("#idle"), "{}", errs[0]);
}

const GEAR: &str = "[[slot]]\nid = \"weapon\"\nname = \"Weapon\"\nstowed_socket = \"hip\"\nwielded_socket = \"hand_r\"\n\n[[slot]]\nid = \"arms\"\nname = \"Arms\"\n\n[[item]]\nid = \"sword\"\nname = \"Sword\"\nmesh = \"models/sword.glb\"\nslots = [\"weapon\"]\n\n";

fn gauntlets(part: &str) -> String {
    format!(
        "[[item]]\nid = \"gauntlets\"\nname = \"Gauntlets\"\nmesh = \"models/gauntlets.glb\"\nslots = [\"arms\"]\nhides = [\"{part}\"]\n\n"
    )
}

fn knight(set: Option<&str>) -> String {
    let set = set.map_or(String::new(), |s| format!("clip_set = \"{s}\"\n"));
    format!(
        "[[character]]\nid = \"knight\"\nname = \"Knight\"\nbody = \"bodies/human.glb\"\n{set}items = [{{ item = \"sword\", equipped = \"weapon\" }}, {{ item = \"gauntlets\", equipped = \"arms\" }}]\n\n"
    )
}

// req: ENG-ANIM-034
#[test]
fn the_cook_fails_on_a_slot_socket_and_a_hidden_part_the_carrier_lacks() {
    let content = [GEAR.to_owned(), gauntlets("forearms_x"), knight(None)].concat();
    let v = validate(&content);
    let errs = errors(&v);
    assert_eq!(errs.len(), 2, "{errs:?}");
    let socket = errs.iter().find(|e| e.contains("`weapon`"));
    let socket = socket.unwrap_or_else(|| panic!("{errs:?}"));
    assert!(
        socket.contains("`hand_r`") && socket.contains("entry `knight`"),
        "{socket}"
    );
    let part = errs.iter().find(|e| e.contains("`gauntlets`"));
    let part = part.unwrap_or_else(|| panic!("{errs:?}"));
    assert!(
        part.contains("`forearms_x`") && part.contains("entry `knight`"),
        "{part}"
    );

    // A clip set's socket on a bone the skeleton has gives the slot its socket, and a part
    // the body has can be hidden.
    let set = "[[clip_set]]\nid = \"armed\"\nmesh = \"bodies/human.glb\"\nsockets = [{ name = \"hand_r\", bone = \"hand_r\" }]\n\n";
    let content = [
        GEAR.to_owned(),
        gauntlets("forearms"),
        set.to_owned(),
        knight(Some("armed")),
    ]
    .concat();
    let v = validate(&content);
    assert!(v.errors.is_empty(), "{:?}", errors(&v));

    // A clip set's socket wins over the skeleton's of its name, so one on a bone the
    // skeleton lacks fails the slot even though the skeleton has a socket of that name.
    let set = "[[clip_set]]\nid = \"armed\"\nmesh = \"bodies/human.glb\"\nsockets = [{ name = \"hand_r\", bone = \"hand_r\" }, { name = \"hip\", bone = \"pelvis\" }]\n\n";
    let content = [
        GEAR.to_owned(),
        gauntlets("forearms"),
        set.to_owned(),
        knight(Some("armed")),
    ]
    .concat();
    let errs = errors(&validate(&content));
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(errs[0].contains("`stowed_socket` `hip`"), "{}", errs[0]);
}
