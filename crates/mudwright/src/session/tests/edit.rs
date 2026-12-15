//! Entering Edit (ENG-EDIT, Opening the editor; ENG-LOOP, Edit), with content in packages.

use mudwright_editor::EditorState;

use super::*;

impl Harness {
    /// Enters Edit and frames until the surroundings around the camera are loaded.
    fn edit_world(&mut self) {
        self.runner.request(Request::to(StateId::EDIT, "test").0);
        self.until(StateId::EDIT, 10);
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..100 {
            self.frame();
            let pending = self.session.borrow().pool.pending();
            if pending > 0 {
                self.session.borrow_mut().pool.wait_for_results(pending);
            }
            if self.session.borrow().surroundings_loaded() {
                return;
            }
        }
        panic!("the surroundings never loaded");
    }

    fn camera(&self) -> Vec3 {
        self.session.borrow().editor_camera().unwrap()
    }
}

fn places() -> String {
    [
        place("home", 0.0, "load_distance = 100\n", "tex/a", ""),
        place("sky", 0.0, "always_loaded = true\n", "tex/b", ""),
        place("far", 500.0, "load_distance = 100\n", "col/a", ""),
    ]
    .concat()
}

// req: ENG-WORLD-035
#[test]
fn entering_edit_loads_the_areas_around_the_camera_and_moving_it_loads_others() {
    let mut h = Harness::new(&places(), 0.0, &[], &[]);
    h.edit_world();
    assert_eq!(h.camera(), Vec3::ZERO, "the first time: the new-game start");
    assert_eq!(h.stage("home"), Some(AreaStage::Loaded));
    assert_eq!(h.stage("sky"), Some(AreaStage::Loaded));
    assert_eq!(h.stage("far"), None);
    h.session
        .borrow_mut()
        .set_editor_camera(Vec3::new(500.0, 0.0, 0.0));
    h.frame();
    h.settle();
    assert_eq!(h.stage("far"), Some(AreaStage::Loaded));
    assert_eq!(h.stage("sky"), Some(AreaStage::Loaded));
    assert_eq!(h.state(), StateId::EDIT, "no Hold in Edit");
    assert_eq!(h.runner.tick_count(), 0, "no tick ran");
}

// req: ENG-EDIT-025
#[test]
fn the_editor_reopens_where_the_last_session_left_its_camera() {
    let dir = Dir::new();
    let file = dir.0.join("editor.toml");
    let open = |h: &mut Harness| {
        h.session.borrow_mut().set_editor_state_file(file.clone());
        h.edit_world();
    };
    let camera = Vec3::new(123.456, 17.25, -8.5);
    // Closed by quitting to the main menu, then by closing the window.
    for close in [StateId::MAIN_MENU, StateId::EXIT] {
        let mut h = Harness::new(&places(), 0.0, &[], &[]);
        open(&mut h);
        h.session.borrow_mut().set_editor_camera(camera);
        h.frame();
        h.runner.request(Request::to(close, "test").0);
        h.until(close, 100);
        drop(h);
        let mut h = Harness::new(&places(), 0.0, &[], &[]);
        open(&mut h);
        assert!(h.camera().distance(camera) < 0.01, "{:?}", h.camera());
        std::fs::remove_file(&file).unwrap();
    }
    // A region other than the new-game start's is reopened, and stored again at the close.
    EditorState {
        region: "cave".to_owned(),
        camera,
        music: false,
    }
    .store(&file)
    .unwrap();
    let with_cave = format!(
        "{}[[place]]\nid = \"grotto\"\nregion = \"cave\"\nscenery = [{{ position = [120, 0, 0], asset = \"tex/b\" }}]\n\n",
        places()
    );
    for _ in 0..2 {
        let mut h = Harness::new(&with_cave, 0.0, &[], &[]);
        open(&mut h);
        assert_eq!(h.session.borrow().regions().unwrap().region(), "cave");
        assert!(h.camera().distance(camera) < 0.01, "{:?}", h.camera());
        h.runner.request(Request::to(StateId::MAIN_MENU, "test").0);
        h.until(StateId::MAIN_MENU, 100);
    }
    // A region that no longer exists: the new-game start.
    EditorState {
        region: "gone".to_owned(),
        camera,
        music: false,
    }
    .store(&file)
    .unwrap();
    let mut h = Harness::new(&places(), 0.0, &[], &[]);
    open(&mut h);
    assert_eq!(h.camera(), Vec3::ZERO);
    assert_eq!(h.session.borrow().regions().unwrap().region(), "vale");
}

// req: ENG-LOOP-043
#[test]
fn a_failed_load_of_the_world_to_edit_ends_in_main_menu_with_the_error() {
    let mut h = Harness::new(&places(), 0.0, &["home"], &[]);
    h.runner.request(Request::to(StateId::EDIT, "test").0);
    h.until(StateId::EDIT, 10);
    h.until(StateId::MAIN_MENU, 100);
    let shown = h.shown.borrow().clone().unwrap_or_default();
    assert!(
        shown.contains("content.mwpk"),
        "the error names the package: {shown}"
    );
    assert!(h.session.borrow().regions().is_none(), "the world unloaded");
}

/// Where a ray straight down at the region's origin hits the terrain.
fn ground_at_origin(h: &Harness) -> f32 {
    ground_at(h, 0.0, 0.0).expect("the terrain is below")
}

/// Where a ray straight down at (`x`, `z`) hits the world layer, if it does.
fn ground_at(h: &Harness, x: f32, z: f32) -> Option<f32> {
    use mudwright_physics::{Layer, QueryFilter};
    use mudwright_world::Physics;
    let s = h.session.borrow();
    s.world
        .resource::<Physics>()
        .world
        .cast_ray(
            Vec3::new(x, 50.0, z),
            Vec3::NEG_Y,
            100.0,
            QueryFilter::layers(Layer::WORLD.mask()),
        )
        .map(|hit| hit.point.y)
}

/// Edit in the region `vale` of the packaged test terrain, with a target root holding its
/// source: 33 samples flat at 0 m in ±100 m, with `layers` layers.
fn terrain_edit(layers: usize) -> (Harness, Dir) {
    use mudwright_physics::{Layers, PhysicsWorld};
    use mudwright_terrain::testkit::{gray16, layer};
    let content = format!(
        "[[region]]\nid = \"vale\"\nterrain = \"{TERRAIN}\"\n\n[[region]]\nid = \"cave\"\n\n{}",
        place("home", 0.0, "", "tex/a", "")
    );
    let physics = PhysicsWorld::new(Layers::new(), TICK.as_secs_f32());
    let mut h = Harness::build(
        &content,
        0.0,
        &[],
        &[],
        Duration::ZERO,
        false,
        Extras {
            physics: Some(physics),
            ..Extras::default()
        },
    );
    h.edit_world();
    let root = Dir::new();
    std::fs::create_dir_all(root.0.join("terrain")).unwrap();
    std::fs::create_dir_all(root.0.join("t")).unwrap();
    let tables: String = (0..layers).map(|n| layer(n, "")).collect();
    let source = format!("heightmap = \"t/height\"\nheight_range = [-100.0, 100.0]\n{tables}");
    std::fs::write(root.0.join(format!("{TERRAIN}.terrain")), source).unwrap();
    std::fs::write(root.0.join("t/height.png"), gray16(33, 33, |_, _| 32768)).unwrap();
    (h, root)
}

// req: ENG-EDIT-024
#[test]
fn a_raise_stroke_in_edit_collides_in_the_next_frame_and_its_undo_lowers_the_ground_again() {
    use mudwright_core::math::Vec2;
    use mudwright_editor::{Brush, Falloff, Heightmap, Sculpt, Sources};

    let (mut h, root) = terrain_edit(1);
    assert!(ground_at_origin(&h).abs() < 0.01);
    let flat = 32768;
    let mut sources = Sources::new(&root.0);

    let brush = Brush {
        radius: 4.0,
        strength: 2.0,
        falloff: Falloff::Smooth,
    };
    let stroked = h
        .session
        .borrow_mut()
        .terrain_stroke(Sculpt::Raise, &brush, &[Vec2::ZERO], &mut sources)
        .unwrap();
    assert!(stroked);
    // The heightmap holds the stroke, in one step.
    let raw = Heightmap::read(&sources, "t/height.png").unwrap().heights[16 * 33 + 16];
    let written = f32::from(raw) / 65535.0 * 200.0 - 100.0;
    assert!((written - 2.0).abs() < 0.01, "{written}");
    assert_eq!(sources.undo_len(), 1);
    // In the next frame, a ray cast at the stroke's center hits the raised height.
    h.frame();
    let hit = ground_at_origin(&h);
    assert!((hit - written).abs() < 1e-3, "{hit} for {written}");

    // Its undo writes the rectangle back and shows the ground as it was, at once.
    h.session.borrow_mut().undo(&mut sources).unwrap();
    let undone = Heightmap::read(&sources, "t/height.png").unwrap();
    assert!(undone.heights.iter().all(|&v| v == flat));
    h.frame();
    let level = f32::from(flat) / 65535.0 * 200.0 - 100.0;
    assert!((ground_at_origin(&h) - level).abs() < 1e-3);
    h.session.borrow_mut().redo(&mut sources).unwrap();
    h.frame();
    assert!((ground_at_origin(&h) - written).abs() < 1e-3);
}

// req: ENG-EDIT-036, ENG-EDIT-037
#[test]
fn a_hole_stroke_in_edit_lets_a_ray_through_in_the_next_frame_and_its_undo_closes_it() {
    use mudwright_core::math::Vec2;
    use mudwright_editor::{Brush, Falloff, Sources};

    let (mut h, root) = terrain_edit(1);
    let original = std::fs::read_to_string(root.0.join(format!("{TERRAIN}.terrain"))).unwrap();
    let mut sources = Sources::new(&root.0);
    let brush = Brush {
        radius: 1.5,
        strength: 1.0,
        falloff: Falloff::Constant,
    };
    // The middle of the cell from 0 to 1 m along X and Z.
    let center = Vec2::new(0.5, 0.5);
    assert!(ground_at(&h, center.x, center.y).is_some());
    with_scene(&h);
    let batch = h
        .session
        .borrow_mut()
        .hole_stroke(true, &brush, &[center], &mut sources)
        .unwrap()
        .unwrap();
    // The batch holds the terrain source, which now names the new hole mask.
    assert_eq!(batch.len(), 1);
    assert!(root.0.join(format!("{TERRAIN}_holes.png")).exists());
    h.frame();
    assert_eq!(
        ground_at(&h, center.x, center.y),
        None,
        "the ray passes through"
    );
    // The scene, which render draws from, has the stroke's cells.
    {
        use mudwright_render::{Scene, TerrainPatch};
        let s = h.session.borrow();
        let patches = &s.world.resource::<Scene>().terrain_patches;
        assert!(
            matches!(patches.last(), Some(TerrainPatch::Holes(p)) if p.holes.contains(&true)),
            "{patches:?}"
        );
    }
    assert!(ground_at(&h, 6.5, 6.5).is_some(), "away from the stroke");

    // One undo removes the mask and its line in the source, and closes the hole at once.
    h.session.borrow_mut().undo(&mut sources).unwrap();
    let text = std::fs::read_to_string(root.0.join(format!("{TERRAIN}.terrain"))).unwrap();
    assert_eq!(text, original);
    assert!(!root.0.join(format!("{TERRAIN}_holes.png")).exists());
    h.frame();
    assert!(ground_at(&h, center.x, center.y).is_some());
    // Its redo creates the mask again and opens the hole again.
    h.session.borrow_mut().redo(&mut sources).unwrap();
    h.frame();
    assert_eq!(ground_at(&h, center.x, center.y), None);
}

/// Gives the harness's world the scene that render draws from, once its terrain is loaded.
fn with_scene(h: &Harness) {
    let mut s = h.session.borrow_mut();
    s.world.insert_resource(mudwright_render::Scene::new());
}

/// The strongest layer at the center point of the scene's latest terrain patch, a paint
/// stroke's preview that render draws.
fn previewed_layer(h: &Harness) -> Option<u8> {
    use mudwright_render::{Scene, TerrainPatch};
    let s = h.session.borrow();
    match s.world.resource::<Scene>().terrain_patches.last()? {
        TerrainPatch::Weights(p) => p
            .get(p.x + p.width / 2, p.z + p.depth / 2)
            .map(|w| w.layers()[0]),
        _ => None,
    }
}

// req: ENG-EDIT-036, ENG-EDIT-037
#[test]
fn a_paint_stroke_in_edit_writes_a_new_weight_image_in_one_commit() {
    use mudwright_core::math::Vec2;
    use mudwright_editor::{Brush, Falloff, Sources};

    let (mut h, root) = terrain_edit(3);
    let mut sources = Sources::new(&root.0);
    let brush = Brush {
        radius: 3.0,
        strength: 1.0,
        falloff: Falloff::Smooth,
    };
    with_scene(&h);
    let batch = h
        .session
        .borrow_mut()
        .paint_stroke(2, &brush, &[Vec2::ZERO], &mut sources)
        .unwrap()
        .unwrap();
    assert_eq!(batch.len(), 1);
    assert!(
        batch[0]
            .1
            .as_deref()
            .unwrap()
            .starts_with("weight_images = [")
    );
    assert!(root.0.join(format!("{TERRAIN}_weights0.png")).exists());
    assert_eq!(sources.undo_len(), 1);

    // The scene, which render draws from, has the stroke's weight points in the next frame,
    // layer 2 at the center; its undo shows layer 0 again, and its redo layer 2.
    h.frame();
    assert_eq!(previewed_layer(&h), Some(2));
    h.session.borrow_mut().undo(&mut sources).unwrap();
    h.frame();
    assert_eq!(previewed_layer(&h), Some(0));
    h.session.borrow_mut().redo(&mut sources).unwrap();
    h.frame();
    assert_eq!(previewed_layer(&h), Some(2));
}
