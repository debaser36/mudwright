//! Loading waits for assets being cooked in a development build (ENG-ASSET-025): with an
//! empty cook cache, the area's scenery is cooked from its glTF source while Loading waits,
//! and Play starts with the scenery's mesh and collision loaded, its collider in, and the
//! player standing on it.

use mudwright_assets::AssetState;
use mudwright_physics::{COLLISION_SUB_ASSET, Layers, Owner, PhysicsWorld};
use mudwright_world::{Aabb, CharacterMotion, MovementMode};

use super::*;

/// The slab's glTF file and buffer: a drawn triangle, and a `UBX_` collision node over a
/// unit box standing on the origin, scaled to 40 × 0.2 × 40 m and lowered so that its top is
/// at height 0.
fn slab_gltf() -> (String, Vec<u8>) {
    let drawn = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    let unit = [-0.5f32, 0.0, -0.5, 0.5, 1.0, 0.5, 0.5, 0.0, -0.5];
    let mut bin: Vec<u8> = drawn
        .iter()
        .chain(&unit)
        .flat_map(|x| x.to_le_bytes())
        .collect();
    bin.extend([0u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()));
    let gltf = r#"{
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 1]}],
        "nodes": [{"mesh": 0, "name": "slab"},
            {"mesh": 1, "name": "UBX_slab", "scale": [40, 0.2, 40], "translation": [0, -0.2, 0]}],
        "meshes": [
            {"name": "slab", "primitives": [{"attributes": {"POSITION": 0}, "indices": 2}]},
            {"name": "hull", "primitives": [{"attributes": {"POSITION": 1}, "indices": 2}]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "type": "VEC3", "count": 3},
            {"bufferView": 1, "componentType": 5126, "type": "VEC3", "count": 3},
            {"bufferView": 2, "componentType": 5125, "type": "SCALAR", "count": 3}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 36},
            {"buffer": 0, "byteOffset": 72, "byteLength": 12}],
        "buffers": [{"uri": "slab.bin", "byteLength": 84}]
    }"#;
    (gltf.to_owned(), bin)
}

/// What the cooker knows of the slab: its box, and that its file has collision.
struct Slab;

impl BoundsSource for Slab {
    fn asset(&self, path: &str) -> Option<Aabb> {
        (path == "models/slab")
            .then(|| Aabb::new(Vec3::new(-20.0, -0.2, -20.0), Vec3::new(20.0, 0.0, 20.0)))
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn has_collision(&self, path: &str) -> bool {
        path == "models/slab"
    }
}

// req: ENG-ASSET-025
#[test]
fn with_an_empty_cook_cache_play_starts_with_the_scenery_cooked_and_the_player_on_it() {
    let src = Dir::new();
    std::fs::create_dir_all(src.0.join("models")).unwrap();
    let (gltf, bin) = slab_gltf();
    std::fs::write(src.0.join("models/slab.gltf"), gltf).unwrap();
    std::fs::write(src.0.join("models/slab.bin"), bin).unwrap();
    // The slab is the only ground: without its collider, the player falls.
    let physics = PhysicsWorld::new(Layers::new(), TICK.as_secs_f32());
    let content = place("home", 0.0, "", "models/slab", "");
    let mut h = Harness::cooking(&content, &src.0, Arc::new(Slab), physics);
    let mesh = AssetId::of("models/slab");
    let collision = AssetId::of(&format!("models/slab#{COLLISION_SUB_ASSET}"));
    h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    // Loading runs until Play; some of its frames find the slab still being cooked.
    let mut waited = 0;
    let mut report = h.frame_ticking();
    for _ in 0..2000 {
        if h.state() == StateId::PLAY {
            break;
        }
        let pending = {
            let s = h.session.borrow();
            if s.assets.state(collision) == AssetState::Loading {
                waited += 1;
            }
            s.pool.pending()
        };
        if pending > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
        report = h.frame_ticking();
    }
    assert_eq!(h.state(), StateId::PLAY);
    assert!(waited > 0, "Loading never saw the slab being cooked");
    // The first frame of Play draws the world, with the slab's own mesh, no placeholder.
    assert_eq!(h.view(), FrameView::World);
    {
        let s = h.session.borrow();
        assert!(s.assets.cooked_count() > 0);
        assert!(s.assets.value(mesh).is_some(), "{:?}", s.assets.state(mesh));
        assert!(s.assets.value(collision).is_some());
    }
    // After the first tick of Play, the player stands on the slab's collider, feet on its top.
    for _ in 0..10 {
        if report.ticks > 0 {
            break;
        }
        report = h.frame_ticking();
    }
    assert!(report.ticks > 0);
    let s = h.session.borrow();
    let player = s.player().unwrap();
    let motion = s.world.get::<CharacterMotion>(player).unwrap();
    assert_eq!(motion.mode(), MovementMode::Grounded);
    let physics = s.world.resource::<mudwright_world::Physics>();
    let capsule = physics.capsule(player).unwrap();
    let ground = physics.world.character(capsule).unwrap().ground.clone();
    assert!(
        matches!(
            ground.map(|g| g.owner),
            Some(Owner::Scenery { ref area, item: 0, .. }) if &**area == "home"
        ),
        "the player doesn't stand on the slab"
    );
    let feet = physics.world.pose(capsule).unwrap().position.y;
    assert!(
        (-1.0e-3..=0.02).contains(&feet),
        "the player's feet are at {feet}, not on the slab's top"
    );
}
