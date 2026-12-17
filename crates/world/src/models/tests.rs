use std::time::{Duration, Instant};

use log::Level;
use mudwright_assets::{CookedAsset, KindId, step2};
use mudwright_content::LogicRegistry;
use mudwright_core::math::{Quat, Vec3, Vec4};
use mudwright_core::serial::{AssetPath, EntryRef};
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Transform, add_transform_propagation};
use mudwright_render::{
    GraphicsSettings, InteriorVolume, MaterialAsset, MeshInstance, Preset, TextureFormat,
    TextureLevel, TextureUploads, base_level, level_count, level_side,
};

use super::*;
use crate::extract::{Extracted, add_extract_systems};
use crate::placed_id;
use crate::stream::{AreaStage, EntityState, Resolved, Slice};
use crate::testkit::*;

/// A rendered fixture with the world layer's models and render-extract, run frame by frame.
struct Kit {
    f: Fixture,
    models: Models,
    s: Schedule,
}

impl Kit {
    fn new(content: &str, extra: Vec<CookedAsset>) -> Self {
        Self::over(Fixture::rendered_with(content, extra))
    }

    /// The frames of a rendered fixture.
    fn over(mut f: Fixture) -> Self {
        let mut b = ScheduleBuilder::new();
        add_transform_propagation(&mut b);
        add_extract_systems(&mut b);
        let s = b.build(&mut f.world);
        Self {
            f,
            models: Models::new(),
            s,
        }
    }

    /// As [`Self::new`], in a development build: assets that no package holds are cooked
    /// from the sources under `src`, which hot reload watches.
    fn with_sources(content: &str, extra: Vec<CookedAsset>, src: &std::path::Path) -> Self {
        let mut k = Self::new(content, extra);
        let cache = k.f.dir.0.join("cache");
        k.f.assets =
            Assets::with_sources(Arc::new(render_kinds()), k.f.stack.clone(), src, &cache, 4);
        k
    }

    /// The textures waiting for the render passes, as (handle, finest level's width).
    fn texture_uploads(&self) -> Vec<(TextureHandle, u32)> {
        self.models
            .gpu
            .iter()
            .filter_map(|w| match w {
                GpuWork::Texture(h, data) => Some((*h, data.width)),
                _ => None,
            })
            .collect()
    }

    /// One frame's step 2 within `slice`, then render-extract.
    fn frame_in(&mut self, slice: Slice) {
        step2(&mut self.f.pool, &mut self.f.assets);
        self.f
            .streaming
            .step(&mut self.f.world, &self.f.assets, slice);
        self.models
            .step(&mut self.f.world, &mut self.f.assets, &self.f.streaming);
        self.s.run_phase(&mut self.f.world, Phase::RenderExtract);
    }

    fn frame(&mut self) {
        self.frame_in(Slice::Unlimited);
    }

    /// Frames until no load is pending.
    fn settle(&mut self) {
        for _ in 0..10_000 {
            self.frame();
            if self.f.pool.pending() == 0 && self.models.loading.is_empty() {
                self.frame();
                return;
            }
            if self.f.pool.pending() > 0 {
                self.f.pool.wait_for_results(1);
            }
        }
        panic!("loads never settled");
    }

    /// Spawns an item entry's entity during play at `x`.
    fn spawn(&mut self, id: u64, item: &str, x: f32) -> Entity {
        self.f
            .streaming
            .spawn_defined(
                &mut self.f.world,
                &mut || id,
                &EntryRef {
                    kind: "item".to_owned(),
                    id: item.to_owned(),
                },
                Transform::from_translation(Vec3::new(x, 0.0, 0.0)),
            )
            .unwrap()
            .1
    }

    /// The mesh instance of an entity, if the main view draws it with the camera 3 m in front
    /// of it.
    fn drawn(&self, e: Entity) -> Option<MeshInstance> {
        let h = self.f.world.resource::<Extracted>().instance(e)?;
        let mut scene = self.f.world.resource_mut::<Scene>();
        let at = Vec3::from(scene.instance(h)?.transform.translation);
        scene.camera.position = at + Vec3::new(0.0, 0.0, 3.0);
        let prepared = scene.prepare(1.0, &GraphicsSettings::preset_values(Preset::High, false));
        prepared
            .main
            .iter()
            .any(|d| d.instance == h)
            .then(|| scene.instance(h).cloned())
            .flatten()
    }

    fn material(&self, h: MaterialHandle) -> Material {
        *self.f.world.resource::<Scene>().material(h).unwrap()
    }

    fn placeholders(&self) -> Placeholders {
        self.models.placeholders.unwrap()
    }

    /// The primitives the main view draws from 80 m above `(x, 0, z)`, looking down.
    fn drawn_from_above(&self, x: f32, z: f32) -> usize {
        let mut scene = self.f.world.resource_mut::<Scene>();
        scene.camera.position = Vec3::new(x, 80.0, z);
        scene.camera.rotation = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        scene
            .prepare(1.0, &GraphicsSettings::preset_values(Preset::High, false))
            .main
            .len()
    }

    /// Applies a place entry of edited content, as a content hot reload does.
    fn reload(&mut self, content: &str, area: &str) {
        let logic = LogicRegistry::new();
        let entry = checked(&self.f.world, content, &logic)
            .into_iter()
            .find(|c| c.entry.kind == "place" && c.entry.id == area)
            .unwrap();
        let (_, table) = rebuilt(&self.f.world, content, &logic);
        let info = table.areas[area].clone();
        let warnings = self
            .f
            .streaming
            .reload_place(&mut self.f.world, &entry, info);
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

fn asset(name: &str, kind: &str, part: Vec<u8>, deps: &[&str]) -> CookedAsset {
    CookedAsset {
        id: AssetRef::parse(name).unwrap().id(),
        name: name.to_owned(),
        kind: KindId::of(kind),
        parts: vec![part],
        dependencies: deps
            .iter()
            .map(|d| AssetRef::parse(d).unwrap().id())
            .collect(),
        sub_assets: Vec::new(),
        file_level: !name.contains('#'),
    }
}

/// A cooked mesh, the placeholder cube's geometry, whose one primitive uses `material`.
fn mesh(name: &str, material: &str) -> CookedAsset {
    let mut m = MeshData::placeholder();
    m.materials = vec![AssetRef::parse(material).unwrap()];
    m.primitives[0].material = Some(0);
    let mut a = asset(name, "mesh", m.encode(), &[material]);
    a.sub_assets = vec![AssetRef::parse(material).unwrap().id()];
    a
}

/// A cooked material whose base color texture is `texture`.
fn material(name: &str, texture: &str) -> CookedAsset {
    let mut textures: [Option<AssetRef>; 5] = Default::default();
    textures[TextureSlot::BaseColor as usize] = Some(AssetRef::parse(texture).unwrap());
    let m = MaterialAsset {
        material: Material {
            metallic: 0.0,
            ..Material::default()
        },
        textures,
    };
    asset(name, "material", m.encode(), &[texture])
}

fn texture(name: &str) -> CookedAsset {
    asset(name, "texture", TextureData::placeholder().encode(), &[])
}

fn corrupt(name: &str, kind: &str) -> CookedAsset {
    asset(name, kind, vec![0xde, 0xad, 0xbe, 0xef], &[])
}

/// A good item: its mesh, material, and texture load.
fn good() -> Vec<CookedAsset> {
    vec![
        texture("tex/good"),
        material("items/good#mat", "tex/good"),
        mesh("items/good", "items/good#mat"),
    ]
}

fn item(id: &str) -> String {
    format!("[[item]]\nid = \"{id}\"\nname = \"{id}\"\nmesh = \"items/{id}\"\n\n")
}

fn content() -> String {
    format!(
        "{}{}{}{}{}",
        item("good"),
        item("badtex"),
        item("badmat"),
        item("badmesh"),
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other"),
    )
}

// req: ENG-REN-033, ENG-ASSET-021, ENG-ASSET-017
#[test]
fn a_texture_mesh_or_material_that_fails_to_load_is_drawn_with_its_placeholder() {
    logs::start();
    let mut list = good();
    list.extend([
        corrupt("tex/bad", "texture"),
        material("items/badtex#mat", "tex/bad"),
        mesh("items/badtex", "items/badtex#mat"),
        corrupt("items/badmat#mat", "material"),
        mesh("items/badmat", "items/badmat#mat"),
        corrupt("items/badmesh", "mesh"),
    ]);
    let mut k = Kit::new(&content(), list);
    k.f.update(0.0);
    k.settle();
    let good = k.spawn(1, "good", 0.0);
    let badtex = k.spawn(2, "badtex", 10.0);
    let badmat = k.spawn(3, "badmat", 20.0);
    let badmesh = k.spawn(4, "badmesh", 30.0);
    k.settle();
    let p = k.placeholders();

    // The good item draws its own mesh, material, and texture.
    let g = k.drawn(good).expect("the good item is drawn");
    assert_ne!(g.mesh, p.mesh);
    assert_ne!(g.materials[0], p.material);
    let texture = k.material(g.materials[0]).textures.base_color;
    assert!(texture.is_some() && texture != Some(p.texture));
    // A corrupt texture: its material and mesh are ready and draw the checkerboard texture.
    let t = k
        .drawn(badtex)
        .expect("the item with a corrupt texture is drawn");
    assert_ne!(t.mesh, p.mesh);
    assert_ne!(t.materials[0], p.material);
    assert_eq!(
        k.material(t.materials[0]).textures.base_color,
        Some(p.texture)
    );
    // A corrupt material: the checkerboard material, the standard one with the checkerboard.
    let m = k
        .drawn(badmat)
        .expect("the item with a corrupt material is drawn");
    assert_ne!(m.mesh, p.mesh);
    assert_eq!(m.materials[0], p.material);
    let checkerboard = k.material(p.material);
    assert_eq!(checkerboard.textures.base_color, Some(p.texture));
    assert!(checkerboard.custom.is_none());
    // A corrupt mesh: the checkered cube.
    let c = k
        .drawn(badmesh)
        .expect("the item with a corrupt mesh is drawn");
    assert_eq!(c.mesh, p.mesh);
    assert_eq!(&*c.materials, &[p.material]);
    // The checkerboard and the cube are uploaded with the rest.
    assert!(k.models.pending_uploads() >= 2 + 2 + 2);

    // One error per failed asset, naming it.
    let errors = logs::at(Level::Error);
    assert_eq!(errors.len(), 3, "{errors:?}");
    for name in ["`tex/bad`", "`items/badmat#mat`", "`items/badmesh`"] {
        assert_eq!(
            errors.iter().filter(|e| e.contains(name)).count(),
            1,
            "{name}: {errors:?}"
        );
    }
    // The game keeps running.
    k.frame();
    assert!(k.drawn(good).is_some());
}

// req: ENG-WORLD-044
#[test]
fn a_run_time_spawn_exists_at_once_and_its_mesh_is_drawn_once_read() {
    let mut k = Kit::new(&content(), good());
    k.f.update(0.0);
    k.settle();
    k.f.assets.set_read_delay(Duration::from_millis(500));
    let start = Instant::now();
    let e = k.spawn(7, "good", 0.0);
    k.frame();
    // In the next tick a condition sees it: `exists` is the query its condition calls.
    let seen = crate::access::lend(&mut k.f.world, &mut k.f.streaming, |w| {
        crate::access::exists(w, 7)
    });
    assert!(seen);
    assert!(k.drawn(e).is_none(), "its mesh is still being read");
    assert!(!k.f.world.has::<Model>(e));
    k.settle();
    assert!(start.elapsed() >= Duration::from_millis(500));
    let drawn = k.drawn(e).expect("drawn once the read completes");
    assert_ne!(drawn.mesh, k.placeholders().mesh);
}

// req: ENG-WORLD-043
#[test]
fn a_stored_npc_from_another_area_is_drawn_in_the_first_frame_it_spawns() {
    let text = format!(
        "[[character]]\nid = \"wolf\"\nname = \"Wolf\"\nbody = \"bodies/wolf\"\n\n{}{}",
        place(
            "den",
            0.0,
            "load_distance = 50\n",
            "{ id = \"rock\", position = [0, 0, 0] }",
            "tex/other"
        ),
        place(
            "hut",
            300.0,
            "load_distance = 50\n",
            "{ id = \"post\", position = [300, 0, 0] }",
            "tex/other"
        ),
    );
    let mut k = Kit::new(&text, Vec::new());
    k.f.update(300.0);
    k.settle();
    // A wolf follows into the hut's area and is stored there when it unloads.
    let wolf =
        k.f.streaming
            .spawn_defined(
                &mut k.f.world,
                &mut || 50,
                &EntryRef {
                    kind: "character".to_owned(),
                    id: "wolf".to_owned(),
                },
                Transform::from_translation(Vec3::new(300.0, 0.0, 0.0)),
            )
            .unwrap()
            .0;
    k.frame();
    k.f.streaming.check_holders(&mut k.f.world);
    k.f.update(1000.0);
    k.settle();
    assert!(matches!(
        k.f.streaming.state_of(wolf),
        Some(EntityState::Stored { holder, .. }) if holder == "hut"
    ));
    let body = AssetRef::parse("bodies/wolf").unwrap().id();
    assert!(!k.f.assets.is_loaded(body), "released with the wolf");
    assert_eq!(k.models.mesh_count(), 0);
    // The area loads again, spawning in slices: the wolf is drawn in its first frame.
    k.f.update(300.0);
    let mut first = None;
    for frame in 0..10_000 {
        k.frame_in(Slice::Budget(Duration::from_micros(200)));
        if let Resolved::Live(e) = k.f.streaming.resolve(wolf) {
            first = Some((frame, k.drawn(e)));
            break;
        }
        if k.f.pool.pending() > 0 {
            k.f.pool.wait_for_results(1);
        }
    }
    let (_, drawn) = first.expect("the wolf spawns");
    let drawn = drawn.expect("drawn in the frame it spawns");
    assert_ne!(drawn.mesh, k.placeholders().mesh);
    k.settle();
    assert_eq!(k.f.stage("hut"), Some(AreaStage::Loaded));
}

// req: ENG-ENT-024
#[test]
fn a_carried_item_draws_nothing_and_a_mesh_no_one_draws_is_released() {
    let text = format!(
        "[[character]]\nid = \"porter\"\nname = \"porter\"\nbody = \"bodies/porter\"\ncomponents = {{ carrier = {{}} }}\n\n{}",
        content()
    );
    let mut k = Kit::new(&text, good());
    k.f.update(0.0);
    k.settle();
    let porter =
        k.f.streaming
            .spawn_defined(
                &mut k.f.world,
                &mut || 8,
                &EntryRef {
                    kind: "character".to_owned(),
                    id: "porter".to_owned(),
                },
                Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)),
            )
            .unwrap()
            .0;
    let e = k.spawn(9, "good", 0.0);
    k.settle();
    assert!(k.drawn(e).is_some());
    let mesh = AssetRef::parse("items/good").unwrap().id();
    // Picked up, it draws nothing; dropped, it is drawn again.
    let mut ids = || 100;
    k.f.streaming
        .transfer(
            &mut k.f.world,
            &mut ids,
            9,
            crate::inventory::Dest::Carrier(porter),
            1,
        )
        .unwrap();
    k.settle();
    assert!(k.drawn(e).is_none(), "carried");
    assert!(!k.f.world.has::<Model>(e));
    assert!(!k.f.assets.is_loaded(mesh), "no one draws it");
    k.f.streaming
        .transfer(&mut k.f.world, &mut ids, 9, crate::inventory::Dest::Drop, 1)
        .unwrap();
    k.settle();
    let Resolved::Live(e) = k.f.streaming.resolve(9) else {
        panic!("dropped into the world")
    };
    assert!(k.drawn(e).is_some(), "dropped");
    // Despawned, its mesh and texture are released, and removed from the GPU too.
    let uploads = k.models.pending_uploads();
    k.f.world.despawn(e);
    k.settle();
    assert_eq!(
        k.models.mesh_count(),
        2,
        "only the porter's body and the yard's scenery"
    );
    assert!(!k.f.assets.is_loaded(mesh));
    assert_eq!(k.models.pending_uploads(), uploads + 2);
}

/// The broom prop: its mesh, material, and texture.
fn broom() -> Vec<CookedAsset> {
    vec![
        texture("tex/broom"),
        material("props/broom#mat", "tex/broom"),
        mesh("props/broom", "props/broom#mat"),
    ]
}

// req: ENG-ANIM-037
#[test]
fn a_held_prop_is_drawn_at_its_npc_and_socket_and_its_mesh_released_when_let_go() {
    let mut k = Kit::new(&content(), broom());
    k.f.update(0.0);
    k.settle();
    let npc = k.f.world.spawn();
    k.f.world
        .insert(npc, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
    let entities = k.f.world.entity_count();
    // The socket moved from 0.2 m to 0.4 m along X in the last tick.
    let at = |x: f32| Transform::from_translation(Vec3::new(x, 1.0, 0.0));
    k.f.world.insert(
        npc,
        ActivityProps(vec![crate::animation::HeldProp {
            mesh: "props/broom".into(),
            socket: "hand".into(),
            transform: at(0.4),
            previous: at(0.2),
        }]),
    );
    k.settle();
    let drawn = |k: &Kit| -> Vec<MeshInstance> {
        let scene = k.f.world.resource::<Scene>();
        let extracted = k.f.world.resource::<Extracted>();
        extracted
            .props(npc)
            .iter()
            .filter_map(|h| scene.instance(*h).cloned())
            .collect()
    };
    let shown = drawn(&k);
    assert_eq!(shown.len(), 1);
    assert_ne!(shown[0].mesh, k.placeholders().mesh, "its own mesh");
    assert!(!shown[0].skinned);
    // Drawn at once at its current transform, as the NPC that just spawned is; a tick later,
    // halfway to the next one, it is drawn halfway between its two socket transforms, at the
    // NPC that stands still.
    assert!((shown[0].transform.translation.x - 2.4).abs() < 1e-5);
    k.f.world.copy_previous_transforms();
    k.f.world.resource_mut::<Scene>().interpolation = 0.5;
    k.frame();
    let x = drawn(&k)[0].transform.translation.x;
    assert!((x - 2.3).abs() < 1e-5, "{x}");
    assert_eq!(k.f.world.entity_count(), entities, "the prop has no entity");
    // Let go of, it is no longer drawn and its mesh is released.
    k.f.world.remove::<ActivityProps>(npc);
    k.settle();
    assert!(drawn(&k).is_empty());
    assert!(
        !k.f.assets
            .is_loaded(AssetRef::parse("props/broom").unwrap().id())
    );
}

// req: ENG-ANIM-037
#[test]
fn the_broom_of_an_npcs_routine_is_loaded_while_the_npc_is_live() {
    let text = format!(
        r#"[[activity]]
id = "sweep"
loop = "sweep"
props = [{{ mesh = "props/broom", socket = "hand" }}]

[[character]]
id = "sweeper"
name = "Sweeper"
body = "items/good"

[[character.plans]]
id = "normal"
periods = [{{ at = "00:00", role = "spot", activity = "sweep" }}]

{}"#,
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"spot\", position = [3, 0, 0] }, \
             { id = \"s\", position = [3, 0, 0], defines = \"sweeper\", roles = { spot = \"spot\" } }",
            "tex/other",
        )
    );
    let mut assets = good();
    assets.extend(broom());
    let mut k = Kit::new(&text, assets);
    k.f.update(0.0);
    k.settle();
    let broom = AssetRef::parse("props/broom").unwrap().id();
    let Resolved::Live(s) = k.f.streaming.resolve(crate::placed_id("yard", "s")) else {
        panic!("the sweeper is live")
    };
    // No tick has run, so it holds no broom yet, but the broom is ready for it.
    assert!(!k.f.world.has::<ActivityProps>(s));
    assert!(k.f.assets.is_loaded(broom));
    assert!(
        k.f.world
            .resource::<PropModels>()
            .0
            .contains_key("props/broom")
    );
    k.f.world.despawn(s);
    k.settle();
    assert!(!k.f.assets.is_loaded(broom));
    assert!(k.f.world.resource::<PropModels>().0.is_empty());
}

/// A rock mesh with its material and texture.
fn rock(name: &str) -> Vec<CookedAsset> {
    vec![
        texture(&format!("tex/{name}")),
        material(&format!("rocks/{name}#mat"), &format!("tex/{name}")),
        mesh(&format!("rocks/{name}"), &format!("rocks/{name}#mat")),
    ]
}

/// A place `quarry` with these scenery items and entities.
fn quarry(scenery: &[String], entities: &str) -> String {
    format!(
        "[[place]]\nid = \"quarry\"\nregion = \"vale\"\nload_distance = 50\nscenery = [{}]\nentities = [{entities}]\n",
        scenery.join(", ")
    )
}

fn rock_at(x: f32, z: f32, mesh: &str) -> String {
    format!("{{ position = [{x}, 0, {z}], asset = \"rocks/{mesh}\", draw_distance = 500 }}")
}

// req: ENG-WORLD-032
#[test]
fn a_rock_added_to_a_loaded_place_is_drawn_without_a_restart() {
    let mut list = rock("granite");
    list.extend(rock("basalt"));
    let two: Vec<String> = (0..2)
        .map(|i| rock_at(i as f32 * 2.0, 0.0, "granite"))
        .collect();
    let mut k = Kit::new(&quarry(&two, ""), list);
    k.f.update(0.0);
    k.settle();
    assert_eq!(k.f.stage("quarry"), Some(AreaStage::Loaded));
    assert_eq!(k.drawn_from_above(2.0, 0.0), 2);

    // One more granite rock: its mesh is loaded, so it is drawn from the next frame.
    let mut three = two.clone();
    three.push(rock_at(4.0, 0.0, "granite"));
    let start = Instant::now();
    k.reload(&quarry(&three, ""), "quarry");
    k.frame();
    assert_eq!(k.drawn_from_above(2.0, 0.0), 3, "drawn in the next frame");
    within_budget("a rock added", start.elapsed(), Duration::from_secs(2));

    // A rock whose mesh isn't loaded: the previous scenery stays drawn while it is read.
    let mut four = three.clone();
    four.push(rock_at(6.0, 0.0, "basalt"));
    k.f.assets.set_read_delay(Duration::from_millis(100));
    let start = Instant::now();
    k.reload(&quarry(&four, ""), "quarry");
    k.frame();
    assert_eq!(
        k.drawn_from_above(2.0, 0.0),
        3,
        "the previous scenery while it loads"
    );
    k.settle();
    assert_eq!(k.drawn_from_above(2.0, 0.0), 4);
    within_budget(
        "a rock with a new mesh added",
        start.elapsed(),
        Duration::from_secs(2),
    );
    k.f.assets.set_read_delay(Duration::ZERO);

    // Unloading removes the scenery and releases its meshes.
    k.f.update(1000.0);
    k.settle();
    assert_eq!(k.drawn_from_above(2.0, 0.0), 0);
    assert_eq!(k.models.mesh_count(), 0);
    for name in ["rocks/granite", "rocks/basalt"] {
        assert!(!k.f.assets.is_loaded(AssetRef::parse(name).unwrap().id()));
    }
}

// req: ENG-WORLD-015
#[test]
fn three_thousand_scenery_objects_are_drawn_and_add_no_entity_or_state() {
    let rocks: Vec<String> = (0..3000)
        .map(|i| rock_at((i % 60) as f32, (i / 60) as f32, "granite"))
        .collect();
    let scarecrow = "{ id = \"scarecrow\", position = [0, 0, 0] }";
    let state = |k: &Kit| {
        let state = crate::state::capture(&k.f.world, &k.f.streaming, "vale", 1);
        crate::state::encode_body(&state, &crate::state::schema_of(&k.f.world)).unwrap()
    };
    let mut k = Kit::new(&quarry(&rocks, scarecrow), rock("granite"));
    k.f.update(0.0);
    k.settle();
    assert_eq!(k.f.stage("quarry"), Some(AreaStage::Loaded));
    assert_eq!(k.f.world.entity_count(), 1, "only the scarecrow");
    assert_eq!(k.drawn_from_above(29.5, 24.5), 3000);
    // The same place with one rock serializes to the same world state.
    let mut one = Kit::new(&quarry(&rocks[..1], scarecrow), rock("granite"));
    one.f.update(0.0);
    one.settle();
    assert_eq!(one.drawn_from_above(29.5, 24.5), 1);
    assert_eq!(state(&k), state(&one));
}

/// A PNG of `side`×`side` texels of one color.
fn png(side: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&rgba.repeat((side * side) as usize))
        .unwrap();
    writer.finish().unwrap();
    out
}

/// White, glTF's default base color factor.
const WHITE: [f32; 4] = [1.0; 4];

/// The source of a one-triangle glTF mesh with sides of `size` meters, from its node's scale,
/// whose material `wood`
/// has the base color factor `color` and the base color texture `tex/wood`, with its buffer:
/// `props/wood.gltf` and `props/wood.bin`.
fn wood_gltf(size: f32, color: [f32; 4]) -> (String, Vec<u8>) {
    let positions = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let mut bin: Vec<u8> = positions.iter().flat_map(|x| x.to_le_bytes()).collect();
    bin.extend([0u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()));
    let [r, g, b, a] = color;
    let gltf = format!(
        r#"{{
        "asset": {{"version": "2.0"}}, "scene": 0, "scenes": [{{"nodes": [0]}}],
        "nodes": [{{"mesh": 0, "scale": [{size}, {size}, {size}]}}],
        "meshes": [{{"name": "wood", "primitives": [
            {{"attributes": {{"POSITION": 0}}, "indices": 1, "material": 0}}]}}],
        "materials": [{{"name": "wood",
            "pbrMetallicRoughness": {{"baseColorFactor": [{r}, {g}, {b}, {a}],
                "baseColorTexture": {{"index": 0}}}}}}],
        "textures": [{{"source": 0}}], "images": [{{"uri": "../tex/wood.png"}}],
        "accessors": [
            {{"bufferView": 0, "componentType": 5126, "type": "VEC3", "count": 3}},
            {{"bufferView": 1, "componentType": 5125, "type": "SCALAR", "count": 3}}],
        "bufferViews": [
            {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
            {{"buffer": 0, "byteOffset": 36, "byteLength": 12}}],
        "buffers": [{{"uri": "wood.bin", "byteLength": 48}}]
    }}"#
    );
    (gltf, bin)
}

/// A wood item in a development build: its mesh, material, and texture `tex/wood` are cooked
/// from sources, the texture from `tex/wood.png` holding `texture`. The yard's scenery item
/// draws the same mesh.
fn wood(texture: &[u8]) -> (Kit, Dir, Entity) {
    wood_from(texture, &wood_gltf(1.0, WHITE).0)
}

/// As [`wood`], with `props/wood.gltf` holding `gltf`.
fn wood_from(texture: &[u8], gltf: &str) -> (Kit, Dir, Entity) {
    let src = Dir::new();
    for dir in ["tex", "props"] {
        std::fs::create_dir_all(src.0.join(dir)).unwrap();
    }
    std::fs::write(src.0.join("tex/wood.png"), texture).unwrap();
    std::fs::write(src.0.join("props/wood.gltf"), gltf).unwrap();
    std::fs::write(src.0.join("props/wood.bin"), wood_gltf(1.0, WHITE).1).unwrap();
    let content = format!(
        "[[item]]\nid = \"wood\"\nname = \"wood\"\nmesh = \"props/wood\"\n\n{}",
        place("yard", 0.0, "load_distance = 50\n", "", "props/wood"),
    );
    let mut k = Kit::with_sources(&content, Vec::new(), &src.0);
    k.f.update(0.0);
    k.settle();
    let e = k.spawn(1, "wood", 0.0);
    k.settle();
    (k, src, e)
}

/// Saves `bytes` as the source file, and runs frames until hot reload has finished.
fn save(k: &mut Kit, src: &Dir, bytes: &[u8]) {
    save_file(k, src, "tex/wood.png", bytes);
}

/// Saves `bytes` as the source file `name`, and runs frames until hot reload has finished.
fn save_file(k: &mut Kit, src: &Dir, name: &str, bytes: &[u8]) {
    std::fs::write(src.0.join(name), bytes).unwrap();
    k.f.assets.check_sources();
    k.settle();
}

impl Kit {
    /// The meshes waiting for the render passes.
    fn mesh_uploads(&self) -> Vec<(MeshHandle, Arc<MeshData>)> {
        self.models
            .gpu
            .iter()
            .filter_map(|w| match w {
                GpuWork::Mesh(h, data) => Some((*h, Arc::clone(data))),
                _ => None,
            })
            .collect()
    }

    /// The mesh and materials of each primitive the main view draws from 3 m in front of the
    /// yard, entities and scenery alike.
    fn drawn_in_yard(&self) -> Vec<(MeshHandle, Arc<[MaterialHandle]>)> {
        let mut scene = self.f.world.resource_mut::<Scene>();
        scene.camera.position = Vec3::new(0.0, 0.5, 3.0);
        scene.camera.rotation = Quat::IDENTITY;
        let prepared = scene.prepare(1.0, &GraphicsSettings::preset_values(Preset::High, false));
        prepared
            .main
            .iter()
            .filter_map(|d| scene.instance(d.instance))
            .map(|i| (i.mesh, Arc::clone(&i.materials)))
            .collect()
    }

    fn instance_of(&self, e: Entity) -> Option<mudwright_render::InstanceHandle> {
        self.f.world.resource::<Extracted>().instance(e)
    }
}

// req: ENG-ASSET-038
#[test]
fn a_reloaded_texture_that_fails_stays_on_screen_and_a_valid_one_swaps_in() {
    logs::start();
    let (mut k, src, e) = wood(&png(8, [200, 120, 40, 255]));
    let instance = k.f.world.resource::<Extracted>().instance(e).unwrap();
    let drawn = k.drawn(e).expect("the wood item is drawn");
    let h = k.material(drawn.materials[0]).textures.base_color.unwrap();
    assert_ne!(h, k.placeholders().texture, "{:?}", logs::at(Level::Error));
    assert!(k.texture_uploads().contains(&(h, 8)));
    // The frame's upload hands the GPU work to the render passes.
    k.models.gpu.clear();

    // A truncated save: the texture on screen is unchanged, with one error naming the file.
    let valid = png(16, [40, 80, 200, 255]);
    save(&mut k, &src, &valid[..valid.len() / 2]);
    assert_eq!(k.drawn(e), Some(drawn.clone()));
    assert_eq!(k.material(drawn.materials[0]).textures.base_color, Some(h));
    assert_eq!(k.texture_uploads(), []);
    assert_eq!(k.models.pending_uploads(), 0);
    let errors = logs::at(Level::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("tex/wood.png"), "{errors:?}");

    // A valid save reloads it: the new version goes to the GPU under the same handle, so the
    // material and the instance that draw it stay as they are.
    save(&mut k, &src, &valid);
    assert_eq!(k.texture_uploads(), [(h, 16)]);
    let scene = k.f.world.resource::<Scene>();
    assert_eq!(
        scene.texture(h).unwrap().levels.len(),
        5,
        "16×16 down to 1×1"
    );
    drop(scene);
    assert_eq!(k.drawn(e), Some(drawn.clone()));
    assert_eq!(k.material(drawn.materials[0]).textures.base_color, Some(h));
    assert_eq!(
        k.f.world.resource::<Extracted>().instance(e),
        Some(instance)
    );
    assert_eq!(logs::at(Level::Error).len(), 1);
}

// req: ENG-ASSET-048
#[test]
fn a_fixed_texture_that_had_failed_replaces_the_checkerboard() {
    logs::start();
    let valid = png(8, [200, 120, 40, 255]);
    let (mut k, src, e) = wood(&valid[..valid.len() / 2]);
    let drawn = k.drawn(e).expect("the wood item is drawn");
    let p = k.placeholders();
    assert_eq!(
        k.material(drawn.materials[0]).textures.base_color,
        Some(p.texture)
    );
    k.models.gpu.clear();

    save(&mut k, &src, &valid);
    let uploads = k.texture_uploads();
    assert_eq!(uploads.len(), 1, "{uploads:?}");
    let (h, width) = uploads[0];
    assert_eq!(width, 8);
    assert_ne!(h, p.texture);
    // The material that drew the checkerboard draws the texture, on the same instance.
    assert_eq!(k.drawn(e), Some(drawn.clone()));
    assert_eq!(k.material(drawn.materials[0]).textures.base_color, Some(h));
    // The checkerboard material that other failed assets share is untouched.
    assert_eq!(k.material(p.material).textures.base_color, Some(p.texture));
}

// req: ENG-REN-062
#[test]
fn a_reloaded_mesh_and_material_are_drawn_in_their_new_versions_by_every_instance() {
    logs::start();
    let (mut k, src, a) = wood(&png(8, [200, 120, 40, 255]));
    let b = k.spawn(2, "wood", 0.5);
    k.settle();
    let (ia, ib) = (k.instance_of(a).unwrap(), k.instance_of(b).unwrap());
    let drawn = k.drawn(a).expect("the wood item is drawn");
    let (mesh, material) = (drawn.mesh, drawn.materials[0]);
    let texture = k.material(material).textures.base_color;
    assert_ne!(mesh, k.placeholders().mesh, "{:?}", logs::at(Level::Error));
    // Two items and the yard's scenery item draw the same mesh and material.
    let before = k.drawn_in_yard();
    assert_eq!(before.len(), 3);
    assert!(
        before
            .iter()
            .all(|(m, ms)| *m == mesh && **ms == [material])
    );
    k.models.gpu.clear();

    // The glTF file re-saved with a mesh twice the size and a red material.
    let start = Instant::now();
    let (gltf, _) = wood_gltf(2.0, [1.0, 0.0, 0.0, 1.0]);
    save_file(&mut k, &src, "props/wood.gltf", gltf.as_bytes());
    within_budget(
        "a mesh and material reloaded",
        start.elapsed(),
        Duration::from_secs(2),
    );
    // The new mesh goes to the GPU under the mesh's handle, and the material changes in place.
    let uploads = k.mesh_uploads();
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].0, mesh);
    assert_eq!(uploads[0].1.bounds_max, Vec3::new(2.0, 2.0, 0.0));
    let red = k.material(material);
    assert_eq!(red.base_color, Vec4::new(1.0, 0.0, 0.0, 1.0));
    assert_eq!(red.textures.base_color, texture);
    // Every instance that used them draws them, and none was made again.
    assert_eq!(k.instance_of(a), Some(ia));
    assert_eq!(k.instance_of(b), Some(ib));
    for e in [a, b] {
        let d = k.drawn(e).unwrap();
        assert_eq!((d.mesh, &*d.materials), (mesh, &[material][..]));
    }
    assert_eq!(k.drawn_in_yard(), before);
    assert!(
        logs::at(Level::Error).is_empty(),
        "{:?}",
        logs::at(Level::Error)
    );
}

// req: ENG-ASSET-040
#[test]
fn a_changed_bin_of_a_drawn_gltf_cooks_it_again_and_reaches_every_instance() {
    let (mut k, src, e) = wood(&png(8, [200, 120, 40, 255]));
    let mesh = k.drawn(e).expect("the wood item is drawn").mesh;
    assert_ne!(mesh, k.placeholders().mesh);
    let cooked = k.f.assets.cooked_count();
    k.models.gpu.clear();
    // The first vertex moves from the origin to 3 m below it.
    let mut bin = wood_gltf(1.0, WHITE).1;
    bin[4..8].copy_from_slice(&(-3.0f32).to_le_bytes());
    bin.push(0);
    save_file(&mut k, &src, "props/wood.bin", &bin);
    assert_eq!(k.f.assets.cooked_count(), cooked + 1, "only the glTF file");
    let uploads = k.mesh_uploads();
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].0, mesh);
    assert_eq!(uploads[0].1.bounds_min, Vec3::new(0.0, -3.0, 0.0));
    assert_eq!(k.drawn(e).unwrap().mesh, mesh);
}

// req: ENG-ASSET-052
#[test]
fn a_missing_asset_is_logged_once_and_an_optional_one_not_at_all() {
    logs::start();
    let mut f = Fixture::rendered(&place("yard", 0.0, "", "", "tex/other"));
    let gone = AssetRef::parse("voice/de/gone").unwrap();
    let optional = f.assets.request_optional(&gone, MODEL_PRIORITY);
    assert!(matches!(
        f.assets.state(optional.id()),
        AssetState::Failed(_)
    ));
    assert!(logs::at(Level::Error).is_empty());
    let _needed = f.assets.request(&gone, MODEL_PRIORITY);
    drop(optional);
    let _again = f.assets.request(&gone, MODEL_PRIORITY);
    let errors = logs::at(Level::Error);
    assert_eq!(errors, ["the asset `voice/de/gone` doesn't exist"]);
}

mudwright_core::serial_struct! {
    /// A game's component that names the mesh its entity shows.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Disguise { pub mesh: AssetPath }
}

/// A rendered yard with a crate, whose world registers [`Disguise`], over a package that
/// also holds `extra`.
fn disguises(extra: Vec<CookedAsset>) -> Kit {
    let crates = "{ id = \"crate\", position = [0, 0, 0] }";
    let content = place("yard", 0.0, "load_distance = 50\n", crates, "tex/other");
    let register = |w: &mut World| w.register_serial::<Disguise>("disguise");
    let f = Fixture::packaged(&content, register, &LogicRegistry::new(), extra, true);
    Kit::over(f)
}

/// The yard's crate, showing the mesh its disguise names.
fn disguised(k: &mut Kit) -> Entity {
    k.f.update(0.0);
    k.settle();
    let Resolved::Live(e) = k.f.streaming.resolve(placed_id("yard", "crate")) else {
        panic!("the crate isn't live");
    };
    let mesh = k.f.world.get::<Disguise>(e).map(|d| d.mesh.0.clone());
    if let Some(mesh) = mesh {
        let mesh = AssetRef::parse(&mesh).unwrap();
        k.f.world.insert(e, ModelAsset(mesh));
    }
    k.settle();
    e
}

// req: ENG-ASSET-052
#[test]
fn a_loaded_save_naming_a_disabled_mods_mesh_shows_the_placeholder_with_one_error() {
    use crate::state::{capture, decode_body, encode_body, install, schema_of};
    logs::start();
    // With the mod's package, the crate shows the mod's mesh, which a save then names.
    let mut k = disguises(good());
    let e = disguised(&mut k);
    let disguise = Disguise {
        mesh: AssetPath("items/good".to_owned()),
    };
    k.f.world.insert(e, disguise.clone());
    disguised(&mut k);
    let drawn = k.drawn(e).expect("the crate is drawn");
    assert_ne!(drawn.mesh, k.placeholders().mesh);
    let schema = schema_of(&k.f.world);
    let state = capture(&k.f.world, &k.f.streaming, "vale", 0);
    let body = encode_body(&state, &schema).unwrap();

    // Without it, the same save loads.
    let mut k = disguises(Vec::new());
    let saved = decode_body(&body, &schema).unwrap();
    let table = k.f.tables["vale"].clone();
    let warnings = install(&saved, &mut k.f.world, &mut k.f.streaming, &table);
    assert!(warnings.is_empty(), "{warnings:?}");
    let e = disguised(&mut k);
    assert_eq!(*k.f.world.get::<Disguise>(e).unwrap(), disguise);
    let p = k.placeholders();
    for _ in 0..10 {
        let drawn = k.drawn(e).expect("the placeholder is drawn");
        assert_eq!((drawn.mesh, &*drawn.materials), (p.mesh, &[p.material][..]));
        k.frame();
    }
    let errors = logs::at(Level::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("`items/good`"), "{errors:?}");
}

// req: ENG-REN-062
#[test]
fn a_fixed_mesh_and_material_that_had_failed_replace_their_placeholders() {
    logs::start();
    let (gltf, _) = wood_gltf(1.0, WHITE);
    let (mut k, src, e) = wood_from(&png(8, [200, 120, 40, 255]), &gltf[..gltf.len() / 2]);
    let instance = k.instance_of(e).unwrap();
    let p = k.placeholders();
    let drawn = k.drawn(e).expect("the wood item is drawn");
    assert_eq!((drawn.mesh, &*drawn.materials), (p.mesh, &[p.material][..]));
    let placeholders = k.drawn_in_yard();
    assert_eq!(placeholders.len(), 2);
    assert!(
        placeholders
            .iter()
            .all(|(m, ms)| *m == p.mesh && **ms == [p.material])
    );

    save_file(&mut k, &src, "props/wood.gltf", gltf.as_bytes());
    // The item draws its own mesh, material, and texture, on the same instance.
    assert_eq!(k.instance_of(e), Some(instance));
    let fixed = k.drawn(e).unwrap();
    assert_ne!(fixed.mesh, p.mesh);
    assert_ne!(fixed.materials[0], p.material);
    let texture = k.material(fixed.materials[0]).textures.base_color;
    assert!(texture.is_some() && texture != Some(p.texture));
    assert!(k.mesh_uploads().iter().any(|(h, _)| *h == fixed.mesh));
    // So does the scenery item, and the placeholders are untouched.
    let yard = k.drawn_in_yard();
    assert_eq!(yard.len(), 2);
    assert!(
        yard.iter()
            .all(|(m, ms)| *m == fixed.mesh && **ms == *fixed.materials)
    );
    assert_eq!(k.material(p.material).textures.base_color, Some(p.texture));
}

/// A cooked `side`×`side` BC7 texture: its base part, then one detail part per finer level.
fn detailed_texture(name: &str, side: u32) -> CookedAsset {
    let format = TextureFormat::Bc7;
    let base = base_level(side, side);
    let level = |l: u8| {
        let s = level_side(side, l);
        vec![l.wrapping_mul(37); format.level_bytes(s, s)]
    };
    let data = TextureData {
        format,
        width: side,
        height: side,
        base,
        levels: (base..level_count(side, side)).map(level).collect(),
    };
    let mut a = asset(name, "texture", data.encode(), &[]);
    for l in (0..base).rev() {
        let s = level_side(side, l);
        let detail = TextureLevel {
            level: l,
            format,
            width: s,
            height: s,
            bytes: level(l),
        };
        a.parts.push(detail.encode());
    }
    a
}

/// A rock whose 1024×1024 texture has three detail parts.
fn detailed_rock(name: &str) -> Vec<CookedAsset> {
    vec![
        detailed_texture(&format!("tex/{name}"), 1024),
        material(&format!("rocks/{name}#mat"), &format!("tex/{name}")),
        mesh(&format!("rocks/{name}"), &format!("rocks/{name}#mat")),
    ]
}

/// Stands in for the GPU: the finest mip level of each texture on it.
#[derive(Default)]
struct FakeGpu(HashMap<TextureHandle, u8>);

impl TextureUploads for FakeGpu {
    fn upload(&mut self, h: TextureHandle, data: &TextureData, details: &[&TextureLevel]) -> bool {
        self.0
            .insert(h, details.first().map_or(data.base, |d| d.level));
        true
    }

    fn other_memory(&self) -> u64 {
        0
    }
}

impl Kit {
    /// One frame as [`Self::frame`], in which every texture made is wanted at its finest
    /// level, as by objects near the camera, then the GPU work and the texture stream run.
    fn streaming_frame(&mut self, frame: &mut u32, gpu: &mut FakeGpu) {
        self.frame();
        let made: Vec<TextureHandle> = self
            .models
            .textures
            .values()
            .filter_map(|s| s.texture)
            .collect();
        for h in made {
            self.models.want_texture(h, 0, 3.0);
        }
        self.run_stream(frame, gpu);
    }

    /// One frame as [`Self::frame`], whose wants are render's estimates from the scene's
    /// camera at 1080p, taken by the next frame's step; then the GPU work and the texture
    /// stream run.
    fn viewed_frame(&mut self, frame: &mut u32, gpu: &mut FakeGpu) {
        self.frame();
        let mut scene = self.f.world.resource_mut::<Scene>();
        let settings = GraphicsSettings::preset_values(Preset::High, false);
        let prepared = scene.prepare(16.0 / 9.0, &settings);
        scene.estimate_wants(&prepared, 1080, &settings);
        drop(scene);
        self.run_stream(frame, gpu);
    }

    /// Hands the GPU work to `gpu` and runs the texture stream.
    fn run_stream(&mut self, frame: &mut u32, gpu: &mut FakeGpu) {
        for work in self.models.gpu.drain(..) {
            match work {
                GpuWork::Texture(h, data) => {
                    gpu.0.insert(h, data.base);
                }
                GpuWork::RemoveTexture(h) => {
                    gpu.0.remove(&h);
                }
                GpuWork::Mesh(..) | GpuWork::RemoveMesh(_) => {}
            }
        }
        let now = f64::from(*frame) / 60.0;
        self.models.stream.0.update(now, &mut self.f.assets, gpu);
        *frame += 1;
    }

    /// Streaming frames until no job is pending and `done` holds.
    fn stream_until(&mut self, frame: &mut u32, gpu: &mut FakeGpu, done: impl Fn(&Self) -> bool) {
        for _ in 0..10_000 {
            self.streaming_frame(frame, gpu);
            if self.f.pool.pending() > 0 {
                self.f.pool.wait_for_results(1);
            } else if done(self) {
                return;
            }
        }
        panic!("streaming never got there");
    }

    /// The scene texture made of a texture asset.
    fn texture_of(&self, name: &str) -> Option<TextureHandle> {
        let id = AssetRef::parse(name).unwrap().id();
        self.models.textures.get(&id).and_then(|s| s.texture)
    }

    /// The stored bytes of a texture's detail parts.
    fn detail_bytes(&self, name: &str) -> u64 {
        let id = AssetRef::parse(name).unwrap().id();
        let entry = self.f.stack.package(0).unwrap().entry(id).unwrap();
        entry.parts[1..].iter().map(|p| p.stored_size()).sum()
    }

    /// How many of a texture's detail parts have arrived.
    fn details_arrived(&self, name: &str) -> usize {
        let id = AssetRef::parse(name).unwrap().id();
        (1..=3)
            .filter(|&p| self.f.assets.detail(id, p).is_some())
            .count()
    }
}

// req: ENG-ASSET-029
#[test]
fn a_teleport_ends_hold_on_base_parts_and_the_area_shows_its_low_mip_levels() {
    let mut list = detailed_rock("granite");
    list.extend(detailed_rock("basalt"));
    let rock_place = |id: &str, x: f32, rock: &str| {
        format!(
            "[[place]]\nid = \"{id}\"\nregion = \"vale\"\nload_distance = 50\nscenery = [{}]\nentities = []\n\n",
            rock_at(x, 0.0, rock)
        )
    };
    let content = format!(
        "{}{}",
        rock_place("quarry", 0.0, "granite"),
        rock_place("mine", 1000.0, "basalt")
    );
    let mut k = Kit::new(&content, list);
    // Every detail part arrives 10 s after its read starts.
    k.f.assets.set_detail_read_delay(Duration::from_secs(10));
    let mut gpu = FakeGpu::default();
    let mut frame = 0;

    // At the quarry, the granite's detail parts are wanted and read, and stay outstanding.
    k.f.update(0.0);
    k.stream_until(&mut frame, &mut gpu, |k| {
        k.texture_of("tex/granite").is_some()
    });
    let made_at = k.f.bytes_read();
    let granite = k.detail_bytes("tex/granite");
    k.stream_until(&mut frame, &mut gpu, |k| {
        k.f.bytes_read() == made_at + granite
    });
    assert_eq!(k.details_arrived("tex/granite"), 0);

    // The teleport: Hold lasts until the mine's base parts are loaded, and not until its
    // detail parts are. The area's entry is read by a job of its own, which can land a frame
    // after the base parts under load, so Hold may end later than they do, never earlier.
    let mine = Vec3::new(1000.0, 0.0, 0.0);
    let start = Instant::now();
    k.f.update(1000.0);
    let base = ["rocks/basalt", "rocks/basalt#mat", "tex/basalt"]
        .map(|n| AssetRef::parse(n).unwrap().id());
    loop {
        k.streaming_frame(&mut frame, &mut gpu);
        let loaded = base
            .iter()
            .all(|&id| k.f.assets.state(id) == AssetState::Ready);
        let hold_ends = k.f.streaming.surroundings_loaded_at(mine);
        assert!(
            loaded || !hold_ends,
            "Hold doesn't end before the base parts load"
        );
        if hold_ends {
            break;
        }
        if k.f.pool.pending() > 0 {
            k.f.pool.wait_for_results(1);
        }
    }
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(k.details_arrived("tex/granite"), 0);
    assert_eq!(k.details_arrived("tex/basalt"), 0);

    // The mine is drawn with its texture's base part while its detail parts are read.
    let shown_at = k.f.bytes_read();
    let basalt_bytes = k.detail_bytes("tex/basalt");
    k.stream_until(&mut frame, &mut gpu, |k| {
        k.f.bytes_read() == shown_at + basalt_bytes
    });
    assert_eq!(k.drawn_from_above(1000.0, 0.0), 1);
    let basalt = k.texture_of("tex/basalt").unwrap();
    let made = k.models.meshes[&base[0]].made.as_ref().unwrap();
    assert_eq!(
        k.material(made.materials[0]).textures.base_color,
        Some(basalt)
    );
    let low = base_level(1024, 1024);
    assert_eq!(gpu.0[&basalt], low, "the 128×128 level and those below it");
    assert_eq!(k.models.stream.0.uploaded(basalt), Some(low));
    assert_eq!(k.details_arrived("tex/basalt"), 0);
    assert!(start.elapsed() < Duration::from_secs(10));
}

// req: ENG-REN-016, ENG-REN-063
#[test]
fn the_texture_stream_loads_what_render_estimates_the_view_wants() {
    let content = quarry(&[rock_at(0.0, 0.0, "granite")], "");
    let mut k = Kit::new(&content, detailed_rock("granite"));
    let mut gpu = FakeGpu::default();
    let mut frame = 0;
    k.f.update(0.0);
    // The camera 0.8 m in front of the rock, whose half-meter cube spans its texture once
    // per face: the 1024×1024 texture's top level is visible.
    k.f.world.resource_mut::<Scene>().camera.position = Vec3::new(0.0, 0.0, 0.8);
    let granite = loop {
        k.viewed_frame(&mut frame, &mut gpu);
        if let Some(t) = k.texture_of("tex/granite")
            && gpu.0.get(&t) == Some(&0)
        {
            break t;
        }
        if k.f.pool.pending() > 0 {
            k.f.pool.wait_for_results(1);
        }
        assert!(frame < 10_000, "the top level never loaded");
    };
    assert_eq!(k.models.stream.0.wanted(granite), Some(0));
    assert_eq!(k.details_arrived("tex/granite"), 3);

    // Turned away from the rock: wanted for 2 s more, then only its base part.
    k.f.world.resource_mut::<Scene>().camera.rotation = Quat::from_rotation_y(std::f32::consts::PI);
    let turned = frame;
    while frame < turned + 110 {
        k.viewed_frame(&mut frame, &mut gpu);
        assert_eq!(k.models.stream.0.wanted(granite), Some(0));
    }
    while frame < turned + 2 * 60 + 2 {
        k.viewed_frame(&mut frame, &mut gpu);
    }
    let base = base_level(1024, 1024);
    assert_eq!(k.models.stream.0.wanted(granite), Some(base));
    assert_eq!(gpu.0[&granite], 0, "the pool has room: the levels stay");
}

/// The textures of the two layers of [`two_layer_terrain`].
const LAYER_TEXTURES: [&str; 6] = [
    "t/l0_color",
    "t/l0_normal",
    "t/l0_orm",
    "t/l1_color",
    "t/l1_normal",
    "t/l1_orm",
];

/// A flat cooked terrain with two layers, whose textures are [`LAYER_TEXTURES`], as the
/// asset `name` depending on them.
fn two_layer_terrain(name: &str) -> CookedAsset {
    let mut t = mudwright_terrain::testkit::shaped(33, 1.0, |_, _| 0.0);
    let mut second = t.layers[0].clone();
    second.base_color = "t/l1_color".to_owned();
    second.normal = "t/l1_normal".to_owned();
    second.orm = "t/l1_orm".to_owned();
    t.layers.push(second);
    asset(
        name,
        crate::terrain::TERRAIN_KIND,
        t.to_bytes(),
        &LAYER_TEXTURES,
    )
}

// req: ENG-TER-020
#[test]
fn a_terrain_layer_whose_base_color_texture_fails_shows_the_checkerboard_and_play_goes_on() {
    logs::start();
    let mut list: Vec<CookedAsset> = LAYER_TEXTURES
        .iter()
        .filter(|&&t| t != "t/l1_color")
        .map(|t| texture(t))
        .collect();
    list.push(corrupt("t/l1_color", "texture"));
    list.push(two_layer_terrain("terrain/vale"));
    let content = format!(
        "[[region]]\nid = \"vale\"\nterrain = \"terrain/vale\"\n\n{}",
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other")
    );
    let mut k = Kit::new(&content, list);
    k.f.update(0.0);
    k.settle();
    // A failed texture isn't a load failure: the terrain loads, and the surroundings with it.
    assert_eq!(
        k.f.streaming.terrain_stage(),
        Some(crate::terrain::TerrainStage::Loaded)
    );
    assert!(k.f.streaming.take_load_failures().is_empty());
    assert!(k.f.streaming.surroundings_loaded());
    let p = k.placeholders();
    let scene = k.f.world.resource::<Scene>();
    assert!(scene.terrain.is_some(), "render draws the region's terrain");
    let layers = scene.terrain_textures.layers.clone();
    assert_eq!(layers.len(), 2);
    // The failed base color is the checkerboard; every other texture is its own.
    assert_eq!(layers[1].base_color, p.texture);
    let own = [
        layers[0].base_color,
        layers[0].normal,
        layers[0].orm,
        layers[1].normal,
        layers[1].orm,
    ];
    for (i, h) in own.iter().enumerate() {
        assert_ne!(*h, p.texture, "texture {i}");
        assert!(scene.texture(*h).is_some());
        assert!(own[..i].iter().all(|o| o != h), "texture {i} is shared");
    }
    drop(scene);
    let errors = logs::at(Level::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("t/l1_color"), "{}", errors[0]);
    // The region unloads: its terrain leaves the scene, and its textures with it.
    let places = k.f.places.clone();
    k.f.streaming
        .unload_region(&mut k.f.world, &mut k.f.assets, &mut k.f.pool, &places);
    k.frame();
    let scene = k.f.world.resource::<Scene>();
    assert!(scene.terrain.is_none());
    assert_eq!(scene.terrain_textures, TerrainTextures::default());
    assert!(own.iter().all(|&h| scene.texture(h).is_none()));
}

/// A flat cooked terrain whose one layer grows two kinds of ground cover, the meshes `t/tuft`
/// and `t/stone`, as the asset `name` depending on them and on its layer's textures.
fn covered_terrain(name: &str) -> CookedAsset {
    let mut t = mudwright_terrain::testkit::shaped(33, 1.0, |_, _| 0.0);
    for mesh in ["t/tuft", "t/stone"] {
        t.layers[0].cover.push(mudwright_terrain::source::Cover {
            mesh: mesh.to_owned(),
            density: 1.0,
            size: (1.0, 1.0),
            min_weight: 0.5,
        });
    }
    let deps: Vec<&str> = LAYER_TEXTURES[..3]
        .iter()
        .copied()
        .chain(["t/tuft", "t/stone"])
        .collect();
    asset(name, crate::terrain::TERRAIN_KIND, t.to_bytes(), &deps)
}

// req: ENG-TER-020
#[test]
fn a_ground_cover_mesh_that_fails_draws_the_checkered_cube_and_play_goes_on() {
    logs::start();
    let mut list: Vec<CookedAsset> = LAYER_TEXTURES[..3].iter().map(|t| texture(t)).collect();
    list.extend([
        texture("tex/grass"),
        material("t/tuft#mat", "tex/grass"),
        mesh("t/tuft", "t/tuft#mat"),
        corrupt("t/stone", "mesh"),
        covered_terrain("terrain/vale"),
    ]);
    let content = format!(
        "[[region]]\nid = \"vale\"\nterrain = \"terrain/vale\"\n\n{}",
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other")
    );
    let mut k = Kit::new(&content, list);
    k.f.update(0.0);
    k.settle();
    assert_eq!(
        k.f.streaming.terrain_stage(),
        Some(crate::terrain::TerrainStage::Loaded)
    );
    assert!(k.f.streaming.take_load_failures().is_empty());
    assert!(k.f.streaming.surroundings_loaded());
    let p = k.placeholders();
    let scene = k.f.world.resource::<Scene>();
    let cover = scene.terrain_cover.clone();
    assert_eq!(cover.len(), 2, "one mesh per kind");
    // The tuft draws its own mesh and material; the failed stone the checkered cube.
    let tuft = cover[0].clone().expect("the tuft's mesh is made");
    assert_ne!(tuft.mesh, p.mesh);
    assert_ne!(tuft.materials[0], p.material);
    let stone = cover[1].clone().expect("the stone's placeholder is made");
    assert_eq!(stone.mesh, p.mesh);
    assert_eq!(&*stone.materials, &[p.material]);
    drop(scene);
    let errors = logs::at(Level::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("`t/stone`"), "{}", errors[0]);
    // The game keeps running.
    k.frame();

    // The region unloads: the terrain's ground cover leaves the scene, its meshes released.
    let places = k.f.places.clone();
    k.f.streaming
        .unload_region(&mut k.f.world, &mut k.f.assets, &mut k.f.pool, &places);
    k.frame();
    assert!(k.f.world.resource::<Scene>().terrain_cover.is_empty());
    for name in ["t/tuft", "t/stone"] {
        let id = AssetRef::parse(name).unwrap().id();
        assert!(!k.models.meshes.contains_key(&id), "{name} is released");
    }
}

// req: ENG-TER-020
#[test]
fn a_terrain_whose_color_map_fails_shows_the_checkerboard_for_it_and_play_goes_on() {
    logs::start();
    let mut list: Vec<CookedAsset> = LAYER_TEXTURES[..3].iter().map(|t| texture(t)).collect();
    // The color map is the terrain's texture sub-asset, as the cooker makes it.
    let map = "terrain/vale#color_map";
    let mut t = mudwright_terrain::testkit::shaped(33, 1.0, |_, _| 0.0);
    t.color_map = Some(map.to_owned());
    let deps: Vec<&str> = LAYER_TEXTURES[..3].iter().copied().chain([map]).collect();
    let mut terrain = asset(
        "terrain/vale",
        crate::terrain::TERRAIN_KIND,
        t.to_bytes(),
        &deps,
    );
    terrain.sub_assets = vec![AssetRef::parse(map).unwrap().id()];
    list.extend([corrupt(map, "texture"), terrain]);
    let content = format!(
        "[[region]]\nid = \"vale\"\nterrain = \"terrain/vale\"\n\n{}",
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other")
    );
    let mut k = Kit::new(&content, list);
    k.f.update(0.0);
    k.settle();
    assert_eq!(
        k.f.streaming.terrain_stage(),
        Some(crate::terrain::TerrainStage::Loaded)
    );
    assert!(k.f.streaming.take_load_failures().is_empty());
    assert!(k.f.streaming.surroundings_loaded());
    let p = k.placeholders();
    let scene = k.f.world.resource::<Scene>();
    assert!(scene.terrain.is_some(), "render draws the region's terrain");
    let textures = scene.terrain_textures.clone();
    // The failed color map is the checkerboard; the layer's textures are their own.
    assert_eq!(textures.color_map, Some(p.texture));
    let layer = &textures.layers[0];
    for h in [layer.base_color, layer.normal, layer.orm] {
        assert_ne!(h, p.texture);
        assert!(scene.texture(h).is_some());
    }
    drop(scene);
    let errors = logs::at(Level::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains(map), "{}", errors[0]);
    // The game keeps running.
    k.frame();
}

#[test]
fn an_interior_volume_scenery_item_takes_effect_while_its_area_is_loaded() {
    let volume = "{ position = [3, 2, 0], rotation = [0, 90, 0], scale = 2, volume = { size = [4, 3, 5], ambient_color = [0.5, 0.4, 0.3], ambient_intensity = 30, exposure_bias = -1.5, directional_off = true, reverb = \"cave\" } }";
    let scenery = [rock_at(0.0, 0.0, "granite"), volume.to_owned()];
    let mut k = Kit::new(&quarry(&scenery, ""), rock("granite"));
    k.f.update(0.0);
    k.settle();
    assert_eq!(k.f.stage("quarry"), Some(AreaStage::Loaded));
    let volumes: Vec<InteriorVolume> = k.f.world.resource::<Scene>().volumes().cloned().collect();
    assert_eq!(volumes.len(), 1);
    let v = &volumes[0];
    assert_eq!(v.position, Vec3::new(3.0, 2.0, 0.0));
    assert!(
        v.rotation
            .angle_between(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
            < 1e-3
    );
    assert_eq!(v.size, Vec3::new(8.0, 6.0, 10.0));
    assert_eq!(v.ambient_color, Vec3::new(0.5, 0.4, 0.3));
    assert_eq!(
        (v.ambient_intensity, v.exposure_bias, v.directional_off),
        (30.0, -1.5, true)
    );
    assert_eq!((&*v.entry, v.index), ("quarry", 1));
    // Unloaded, it is gone.
    k.f.update(1000.0);
    k.settle();
    assert_eq!(k.f.world.resource::<Scene>().volumes().count(), 0);
}
