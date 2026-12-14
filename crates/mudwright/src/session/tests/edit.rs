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
