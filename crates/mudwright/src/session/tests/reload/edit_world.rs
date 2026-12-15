//! The edit-mode world (ENG-EDIT, The edit-mode world; Edits reach sources on commit), with
//! content in a directory of source files.

use std::process::Command;

use mudwright_editor::{MoveHandle, Sources, ViewportCamera, egui};

use super::commits::{cooked, move_crate};
use super::*;

/// A yard at the origin with a marker and a routine NPC, and, 150 m off, a hut with the bed
/// the NPC's routine sends it to from 20:00.
const HOMES: &str = r#"[[place]]
id = "yard"
region = "vale"
load_distance = 50
entities = [{ id = "post", position = [10.0, 0.0, 0.0] }, { id = "w", position = [4.0, 0.0, 0.0], defines = "watch", roles = { post = "yard#post", bed = "hut#bench" } }]

[[place]]
id = "hut"
region = "vale"
load_distance = 50
entities = [{ id = "bench", position = [150.0, 0.0, 0.0] }]
"#;

const DAY: &str = r#"[[activity]]
id = "stand"
loop = "idle"

[[character]]
id = "watch"
name = "Watch"
body = "bodies/dummy"

[[character.plans]]
id = "normal"
periods = [{ at = "08:00", role = "post", activity = "stand" }, { at = "20:00", role = "bed", activity = "stand" }]
"#;

const BENCH: Vec3 = Vec3::new(150.0, 0.0, 0.0);

impl Live {
    /// Enters Edit from the main menu and frames until the surroundings are loaded.
    fn edit_world(&mut self) {
        self.runner.request(Request::to(StateId::EDIT, "test").0);
        self.until(StateId::EDIT);
        self.frames(10);
    }
}

fn yard_files() -> [(&'static str, &'static str); 3] {
    [
        ("region.toml", REGION),
        ("yard.toml", YARD),
        ("hero.toml", HERO),
    ]
}

// req: ENG-EDIT-013
#[test]
fn a_placed_npc_stands_at_its_placed_position_whatever_its_routine_says() {
    let mut live = Live::boot(&[
        ("region.toml", REGION),
        ("places.toml", HOMES),
        ("watch.toml", DAY),
        ("hero.toml", HERO),
    ]);
    live.edit_world();
    let npc = placed_id("yard", "w");
    let placed = Vec3::new(4.0, 0.0, 0.0);
    // 22:00: the routine puts the NPC at its bed, in the hut's area.
    live.session.borrow_mut().set_editor_clock(1, 22 * 60);
    live.frames(30);
    assert_eq!(live.position(npc), Some(placed));
    assert!(live.session.borrow_mut().routine_ghosts().is_empty());
    // With the preview on, a ghost stands at its derived position.
    live.session.borrow_mut().set_routine_preview(true);
    let ghosts = live.session.borrow_mut().routine_ghosts();
    let ghost = ghosts.iter().find(|g| g.id == npc).unwrap();
    assert!(ghost.position.distance(BENCH) < 0.01, "{ghost:?}");
    assert_eq!(ghost.placed, placed);
    assert_eq!(ghost.name, "yard#w");
    assert_eq!(ghost.step, "plan `normal`, from 20:00: `stand` at `bed`");
    // Loading the area the routine names spawns no second NPC there.
    live.session.borrow_mut().set_editor_camera(BENCH);
    live.frames(30);
    assert!(live.position(npc).is_none_or(|p| p == placed));
    live.session.borrow_mut().set_editor_camera(Vec3::ZERO);
    live.frames(30);
    assert_eq!(live.position(npc), Some(placed));
    // Editing its place entry moves it, with no routine in the way.
    live.edit("places.toml", "[4.0, 0.0, 0.0]", "[6.0, 0.0, 0.0]");
    live.within_budget("the moved NPC", |s| {
        position(s, npc) == Some(Vec3::new(6.0, 0.0, 0.0))
    });
    assert_eq!(live.runner.tick_count(), 0, "no tick ran in Edit");
}

/// Set in the child of the kill test: the content root it commits to before it dies.
const KILL: &str = "MUDWRIGHT_EDIT_KILL";

#[test]
fn edit_kill_child() {
    let Ok(root) = std::env::var(KILL) else {
        return;
    };
    Sources::new(root).commit(&move_crate(7.5)).unwrap();
    std::process::abort();
}

// req: ENG-EDIT-001
#[test]
fn a_commit_is_in_the_next_editor_session_when_the_process_dies_right_after_it() {
    let root = Dir::new();
    for (name, text) in yard_files() {
        std::fs::write(root.0.join(name), text).unwrap();
    }
    let test = concat!(module_path!(), "::edit_kill_child");
    let test = test.split_once("::").unwrap().1;
    let out = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(KILL, &root.0)
        .output()
        .unwrap();
    assert!(!out.status.success(), "the child wasn't killed: {out:?}");

    let mut live = Live::open(root);
    live.edit_world();
    assert!(
        live.text("yard.toml")
            .contains("position = [7.5, 0.0, 0.0]")
    );
    assert_eq!(
        live.position(placed_id("yard", "crate")),
        Some(Vec3::new(7.5, 0.0, 0.0))
    );
}

// req: ENG-EDIT-002
#[test]
fn moving_an_entity_with_the_handle_matches_the_same_hand_edit() {
    let (mut edited, mut by_hand) = (Live::boot(&yard_files()), Live::boot(&yard_files()));
    edited.edit_world();
    by_hand.edit_world();
    let id = placed_id("yard", "crate");
    let to = Vec3::new(7.1, 0.0, -2.0);
    let mut sources = Sources::new(&edited.root.0);
    let batch = {
        let mut s = edited.session.borrow_mut();
        let drag = s.begin_move(id).unwrap();
        // The drag previews on the live entity and writes nothing.
        s.preview_move(&drag, Vec3::new(5.0, 0.0, 0.0));
        assert_eq!(position(&s, id), Some(Vec3::new(5.0, 0.0, 0.0)));
        assert_eq!(
            std::fs::read_to_string(edited.root.0.join("yard.toml")).unwrap(),
            YARD
        );
        s.commit_move(drag, to, &mut sources).unwrap()
    };
    edited.content.hand(batch);
    by_hand.edit(
        "yard.toml",
        "position = [2.0, 0.0, 0.0]",
        "position = [7.1, 0.0, -2.0]",
    );
    for live in [&mut edited, &mut by_hand] {
        live.within_budget("the crate moving", |s| position(s, id) == Some(to));
    }
    assert_eq!(edited.text("yard.toml"), by_hand.text("yard.toml"));
    assert_eq!(cooked(&edited), cooked(&by_hand));
    assert_eq!(sources.undo_len(), 1);
}

/// Runs one editor frame of the move handle at `id` with these pointer events, giving its
/// commit.
fn handle_frame(
    live: &Live,
    ctx: &egui::Context,
    handle: &mut MoveHandle,
    id: u64,
    events: Vec<egui::Event>,
    sources: &mut Sources,
) -> Option<Result<mudwright_editor::ReloadBatch, mudwright_editor::EditError>> {
    let input = egui::RawInput {
        screen_rect: Some(handle_view().rect),
        events,
        ..egui::RawInput::default()
    };
    let mut got = None;
    let mut output = ctx.run_ui(input, |ui| {
        got = live
            .session
            .borrow_mut()
            .move_handle(ui, &handle_view(), handle, id, sources);
    });
    std::mem::take(&mut output.shapes);
    output.drop_without_applying_deltas();
    got
}

/// The editor camera 10 m in front of the yard's crate, on an 800 × 600 viewport.
fn handle_view() -> ViewportCamera {
    ViewportCamera {
        position: Vec3::new(2.0, 0.0, 10.0),
        rotation: mudwright_core::math::Quat::IDENTITY,
        fov_y: 60f32.to_radians(),
        near: 0.1,
        rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)),
    }
}

fn press(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

// req: ENG-EDIT-002
#[test]
fn dragging_the_drawn_handle_with_the_pointer_matches_the_same_hand_edit() {
    let (mut edited, mut by_hand) = (Live::boot(&yard_files()), Live::boot(&yard_files()));
    edited.edit_world();
    by_hand.edit_world();
    let id = placed_id("yard", "crate");
    let mut sources = Sources::new(&edited.root.0);
    let ctx = egui::Context::default();
    let mut handle = MoveHandle::new();
    let base = handle_view().project(Vec3::new(2.0, 0.0, 0.0)).unwrap();
    // The X arrow, grabbed halfway; 1 m is about 52 points at the crate's depth.
    let grab = base + egui::vec2(45.0, 1.0);
    let to = grab + egui::vec2(262.0, 30.0);
    let mut frame =
        |live: &Live, events| handle_frame(live, &ctx, &mut handle, id, events, &mut sources);
    assert!(
        frame(
            &edited,
            vec![egui::Event::PointerMoved(grab), press(grab, true)]
        )
        .is_none()
    );
    assert!(frame(&edited, vec![egui::Event::PointerMoved(to)]).is_none());
    // The drag shows on the live entity, snapped to the grid, and writes nothing.
    assert_eq!(edited.position(id), Some(Vec3::new(7.0, 0.0, 0.0)));
    assert_eq!(edited.text("yard.toml"), YARD);
    let batch = frame(&edited, vec![press(to, false)]).unwrap().unwrap();
    edited.content.hand(batch);
    by_hand.edit(
        "yard.toml",
        "position = [2.0, 0.0, 0.0]",
        "position = [7.0, 0.0, 0.0]",
    );
    let at = Vec3::new(7.0, 0.0, 0.0);
    for live in [&mut edited, &mut by_hand] {
        live.within_budget("the crate moving", |s| position(s, id) == Some(at));
    }
    assert_eq!(edited.text("yard.toml"), by_hand.text("yard.toml"));
    assert_eq!(cooked(&edited), cooked(&by_hand));

    // Escape during a drag puts the crate back and commits nothing.
    let base = handle_view().project(at).unwrap();
    let grab = base + egui::vec2(45.0, 1.0);
    frame(
        &edited,
        vec![egui::Event::PointerMoved(grab), press(grab, true)],
    );
    frame(
        &edited,
        vec![egui::Event::PointerMoved(grab + egui::vec2(-200.0, 0.0))],
    );
    assert_ne!(edited.position(id), Some(at));
    let escape = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    assert!(frame(&edited, vec![escape]).is_none());
    assert_eq!(edited.position(id), Some(at));
    assert_eq!(sources.undo_len(), 1);
}

// req: ENG-EDIT-002
#[test]
fn cancelling_a_drag_or_failing_to_write_it_puts_the_entity_back() {
    let mut live = Live::boot(&yard_files());
    live.edit_world();
    let id = placed_id("yard", "crate");
    let from = Some(Vec3::new(2.0, 0.0, 0.0));
    let mut sources = Sources::new(&live.root.0);
    {
        let mut s = live.session.borrow_mut();
        let drag = s.begin_move(id).unwrap();
        s.preview_move(&drag, Vec3::new(9.0, 0.0, 0.0));
        s.cancel_move(drag);
        assert_eq!(position(&s, id), from);
    }
    let path = live.root.0.join("yard.toml");
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions.clone()).unwrap();
    {
        let mut s = live.session.borrow_mut();
        let drag = s.begin_move(id).unwrap();
        let error = s
            .commit_move(drag, Vec3::new(9.0, 0.0, 0.0), &mut sources)
            .unwrap_err();
        assert_eq!(error.file(), Some("yard.toml"));
        assert_eq!(position(&s, id), from);
    }
    assert_eq!(live.text("yard.toml"), YARD);
    assert_eq!(sources.undo_len(), 0);
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
}

/// The scenery items of the yard's place entry as the world reads it, as (asset, position).
fn yard_scenery(s: &Session) -> Vec<(String, Vec3)> {
    let entry = s.source.places.read("yard").unwrap().entry;
    let Some(mudwright_content::ValueKind::Array(items)) =
        entry.fields.get("scenery").map(|v| &v.kind)
    else {
        return Vec::new();
    };
    items
        .iter()
        .map(|i| {
            let asset = i.get("asset").and_then(mudwright_content::Value::as_str);
            let Some(mudwright_content::ValueKind::Array(p)) = i.get("position").map(|v| &v.kind)
            else {
                panic!("an item without a position");
            };
            let n = |v: &mudwright_content::Value| match v.kind {
                mudwright_content::ValueKind::Float(f) => f as f32,
                _ => panic!("a position that isn't floats"),
            };
            let p = Vec3::new(n(&p[0]), n(&p[1]), n(&p[2]));
            (asset.unwrap().to_owned(), p)
        })
        .collect()
}

// req: ENG-EDIT-023
#[test]
fn a_scatter_stroke_adds_its_items_to_the_active_place_entry_in_one_commit_that_one_undo_removes() {
    let mut live = Live::boot(&yard_files());
    live.edit_world();
    let preset = mudwright_content::ScatterPreset {
        assets: vec![("rocks/small".to_owned(), 1.0)],
        density: 0.1,
        spacing: 1.5,
        rotation: [0.0, 360.0],
        scale: [1.0, 1.0],
        sink: [0.0, 0.1],
        align: true,
        slope_limit: 30.0,
    };
    // 100 m² of the flat floor, off the crate.
    let stroke = mudwright_editor::Stroke {
        path: vec![Vec3::new(20.0, 0.0, 0.0)],
        radius: (100.0 / std::f32::consts::PI).sqrt(),
    };
    let mut sources = Sources::new(&live.root.0);
    let batch = {
        let s = live.session.borrow();
        s.scatter_stroke("yard", &preset, &stroke, 11, &mut sources)
            .unwrap()
            .unwrap()
    };
    live.content.hand(batch);
    live.within_budget("the scattered items", |s| !yard_scenery(s).is_empty());
    let items = yard_scenery(&live.session.borrow());
    assert!((7..=13).contains(&items.len()), "{}", items.len());
    for (i, (asset, p)) in items.iter().enumerate() {
        assert_eq!(asset, "rocks/small");
        assert!((-0.1..=0.0).contains(&p.y), "on the floor: {p}");
        for (_, q) in &items[i + 1..] {
            assert!(p.with_y(0.0).distance(q.with_y(0.0)) >= 1.5);
        }
    }
    assert_eq!(sources.undo_len(), 1);
    let batch = sources.undo().unwrap();
    live.content.hand(batch);
    live.within_budget("the undone stroke", |s| yard_scenery(s).is_empty());
    assert_eq!(live.text("yard.toml"), YARD);

    // The erase mode takes them out again, in one commit.
    let batch = {
        let s = live.session.borrow();
        s.scatter_stroke("yard", &preset, &stroke, 12, &mut sources)
            .unwrap()
            .unwrap()
    };
    live.content.hand(batch);
    live.within_budget("the second stroke", |s| !yard_scenery(s).is_empty());
    let batch = {
        let s = live.session.borrow();
        s.erase_stroke("yard", &preset, &stroke, &mut sources)
            .unwrap()
            .unwrap()
    };
    live.content.hand(batch);
    live.within_budget("the erased items", |s| yard_scenery(s).is_empty());
    assert!(
        live.session
            .borrow()
            .erase_stroke("yard", &preset, &stroke, &mut sources)
            .unwrap()
            .is_none()
    );
}

// req: ENG-EDIT-003
#[test]
fn a_hundred_commits_to_a_placed_entity_each_show_within_half_a_second() {
    let mut live = Live::boot(&yard_files());
    live.edit_world();
    let id = placed_id("yard", "crate");
    let mut sources = Sources::new(&live.root.0);
    let mut slowest = Duration::ZERO;
    for i in 0..100u8 {
        let to = Vec3::new(3.0 + f32::from(i) * 0.25, 0.0, 0.0);
        let (saved, start) = (live.now, Instant::now());
        let batch = {
            let mut s = live.session.borrow_mut();
            let drag = s.begin_move(id).unwrap();
            let batch = s.commit_move(drag, to, &mut sources).unwrap();
            // Put the live entity back, so only hot reload can show the change.
            let drag = s.begin_move(id).unwrap();
            let back = Vec3::new(2.0, 0.0, 0.0);
            s.preview_move(&drag, back);
            batch
        };
        live.content.hand(batch);
        while live.position(id) != Some(to) {
            live.frame();
            let elapsed = (live.now - saved).max(start.elapsed());
            assert!(
                elapsed < Duration::from_millis(500),
                "commit {i}: {elapsed:?} (simulated {:?}, wall {:?})",
                live.now - saved,
                start.elapsed()
            );
        }
        slowest = slowest.max((live.now - saved).max(start.elapsed()));
    }
    assert!(slowest < Duration::from_millis(500), "{slowest:?}");
    assert_eq!(sources.undo_len(), 100);
}
