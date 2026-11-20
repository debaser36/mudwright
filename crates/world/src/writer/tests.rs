use std::time::Duration;

use mudwright_core::WorkerPool;
use mudwright_core::serial::{FieldType, Value};

use super::*;
use crate::savefile::{BuildInfo, SaveKind, SchemaCategory, decode_save};
use crate::slots::new_playthrough;
use crate::state::{Held, SectionKey, WorldState, decode_body};
use crate::testkit::Dir;

fn build() -> BuildInfo {
    BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 1,
        oldest_supported: 1,
    }
}

fn schema() -> Vec<SchemaEntry> {
    vec![SchemaEntry {
        category: SchemaCategory::Component,
        name: "spot".to_owned(),
        ty: FieldType::F32,
    }]
}

fn state(x: f32) -> WorldState {
    let mut s = WorldState {
        region: "vale".to_owned(),
        ..WorldState::default()
    };
    s.area_record.insert(5, Held::Region);
    s.sections.insert(
        SectionKey::Region(String::new()),
        vec![crate::state::EntityRecord {
            id: 5,
            entry: None,
            parent: None,
            carrier: None,
            components: vec![("spot".to_owned(), Value::F32(x))],
            lost: Vec::new(),
            raw: None,
        }],
    );
    s
}

fn capture(slot: Slot, p: [u8; 16], x: f32) -> Capture {
    Capture {
        slot,
        state: state(x).into(),
        schema: schema(),
        listing: Listing {
            playthrough: p,
            kind: SaveKind::Manual,
            sequence: 0,
            made_at: 0,
            played: 0,
            build: "test".to_owned(),
            game_value: Vec::new(),
            thumbnail: None,
        },
        mods: Vec::new(),
        capture_time: Duration::from_micros(250),
        thumbnail: None,
    }
}

fn kinded(slot: Slot, p: [u8; 16], x: f32) -> Capture {
    let mut c = capture(slot.clone(), p, x);
    c.listing.kind = match slot {
        Slot::Quick => SaveKind::Quick,
        Slot::Auto => SaveKind::Auto,
        _ => SaveKind::Manual,
    };
    c
}

fn writer(dir: &Dir, autosaves: usize) -> SaveWriter {
    SaveWriter::new(SaveStore::new(&dir.0, build(), autosaves), "testgame", 1)
}

/// Pumps writes until none is pending, returning the reports.
fn drain(w: &mut SaveWriter, pool: &mut WorkerPool<()>) -> Vec<WriteReport> {
    let mut all = Vec::new();
    for _ in 0..1000 {
        w.pump(pool);
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
        pool.apply_results(&mut (), || true);
        all.extend(w.take_reports());
        if w.pending() == 0 {
            break;
        }
    }
    all
}

fn spot(path: &std::path::Path) -> f32 {
    let file = decode_save(&std::fs::read(path).unwrap(), &build()).unwrap();
    let state = decode_body(&file.body, &file.schema).unwrap();
    match state.entities().next().unwrap().components[0].1 {
        Value::F32(x) => x,
        _ => panic!(),
    }
}

// req: ENG-SAVE-066
#[test]
fn waiting_captures_follow_the_kind_rules() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    w.hooks.stall();
    for i in 0..10 {
        w.queue(kinded(Slot::Auto, p, i as f32)).unwrap();
        w.pump(&mut pool);
    }
    // One writing (the first), one waiting (the last).
    assert_eq!(w.pending(), 2);
    for i in 0..3 {
        w.queue(kinded(Slot::NewManual, p, 100.0 + i as f32))
            .unwrap();
    }
    w.queue(kinded(Slot::NewManual, p, 200.0)).unwrap();
    let e = w.queue(kinded(Slot::NewManual, p, 300.0)).unwrap_err();
    assert!(e.contains("rejected"));
    w.hooks.release();
    let reports = drain(&mut w, &mut pool);
    assert_eq!(reports.len(), 6);
    assert!(reports.iter().all(|r| r.result.is_ok()));
    let names: Vec<String> = w
        .store()
        .list()
        .iter()
        .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    for n in ["manual-1", "manual-2", "manual-3", "manual-4"] {
        assert!(names.contains(&n.to_owned()), "{names:?}");
    }
    let autos: Vec<f32> = w
        .store()
        .list()
        .iter()
        .filter(|e| e.listing.as_ref().is_ok_and(|l| l.kind == SaveKind::Auto))
        .map(|e| spot(&e.path))
        .collect();
    let mut autos = autos;
    autos.sort_by(f32::total_cmp);
    assert_eq!(autos, [0.0, 9.0], "the first and the last autosave");
}

// req: ENG-SAVE-072
#[test]
fn every_waiting_capture_is_written_after_exit() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    w.hooks.stall();
    w.queue(kinded(Slot::NewManual, p, 1.0)).unwrap();
    w.pump(&mut pool);
    w.queue(kinded(Slot::Auto, p, 2.0)).unwrap();
    w.queue(kinded(Slot::Quick, p, 3.0)).unwrap();
    // Quitting: queued jobs other than save writes drop, and Exit keeps pumping.
    pool.shutdown();
    w.hooks.release();
    let reports = drain(&mut w, &mut pool);
    assert_eq!(reports.len(), 3);
    for e in w.store().list() {
        assert!(e.listing.is_ok());
        let _ = spot(&e.path);
    }
}

// req: ENG-SAVE-073
#[test]
fn a_failed_write_reports_the_save_and_cause_and_keeps_the_previous_one() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    w.queue(kinded(Slot::Quick, p, 1.0)).unwrap();
    let first = drain(&mut w, &mut pool);
    let path = first[0].result.clone().unwrap();
    // A full disk, simulated by the hook.
    *w.hooks.fail_after.lock().unwrap() = Some(10);
    w.queue(kinded(Slot::Quick, p, 2.0)).unwrap();
    let failed = drain(&mut w, &mut pool);
    let e = failed[0].result.clone().unwrap_err();
    assert!(e.contains("quick") && e.contains("failed"), "{e}");
    assert_eq!(spot(&path), 1.0, "the previous save still loads");
    *w.hooks.fail_after.lock().unwrap() = None;
    // A read-only directory.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let folder = path.parent().unwrap().to_path_buf();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        w.queue(kinded(Slot::Quick, p, 3.0)).unwrap();
        let failed = drain(&mut w, &mut pool);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = failed[0].result.clone().unwrap_err();
        assert!(e.to_lowercase().contains("permission"), "{e}");
        assert_eq!(spot(&path), 1.0);
    }
}

// req: ENG-SAVE-029
#[test]
fn a_change_during_a_write_doesnt_reach_the_file() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    let mut live_state = state(1.0);
    w.hooks.stall();
    let mut c = kinded(Slot::Quick, p, 0.0);
    c.state = live_state.clone().into();
    w.queue(c).unwrap();
    w.pump(&mut pool);
    // The stored NPC moves during the write.
    live_state
        .sections
        .values_mut()
        .flatten()
        .next()
        .unwrap()
        .components[0]
        .1 = Value::F32(50.0);
    w.hooks.release();
    let r = drain(&mut w, &mut pool);
    assert_eq!(spot(&r[0].result.clone().unwrap()), 1.0);
}

// req: ENG-SAVE-023
#[test]
fn each_save_reports_its_times_and_sizes() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    w.queue(kinded(Slot::Quick, new_playthrough(), 1.0))
        .unwrap();
    let r = &drain(&mut w, &mut pool)[0];
    assert!(r.capture_time > Duration::ZERO && r.write_time > Duration::ZERO);
    assert!(r.file_size > 0 && r.world_size > 0);
}

// req: ENG-SAVE-024
#[test]
fn a_world_state_past_the_size_warns_once() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    w.set_warning_size(1 << 20);
    assert!(w.size_check(1 << 19).is_none());
    let warning = w.size_check(2 << 20).unwrap();
    assert!(
        warning.contains(&(2u64 << 20).to_string()) && warning.contains(&(1u64 << 20).to_string())
    );
    assert!(w.size_check(3 << 20).is_none(), "once per process run");
    let mut d = writer(&dir, 3);
    assert!(d.size_check(DEFAULT_WARNING_SIZE).is_none());
    assert!(d.size_check(DEFAULT_WARNING_SIZE + 1).is_some());
}

// req: ENG-SAVE-070
#[test]
fn a_lowered_autosave_count_holds_after_the_next_autosave() {
    let dir = Dir::new();
    let mut w = writer(&dir, 5);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    for i in 0..5 {
        w.queue(kinded(Slot::Auto, p, i as f32)).unwrap();
        drain(&mut w, &mut pool);
    }
    w.store_mut().set_autosaves(3);
    *w.hooks.fail_after.lock().unwrap() = Some(1);
    w.queue(kinded(Slot::Auto, p, 9.0)).unwrap();
    drain(&mut w, &mut pool);
    assert_eq!(w.store().list().len(), 5, "a failed write deletes nothing");
    *w.hooks.fail_after.lock().unwrap() = None;
    w.queue(kinded(Slot::Auto, p, 10.0)).unwrap();
    drain(&mut w, &mut pool);
    let mut left: Vec<f32> = w.store().list().iter().map(|e| spot(&e.path)).collect();
    left.sort_by(f32::total_cmp);
    assert_eq!(left, [3.0, 4.0, 10.0]);
}

// req: ENG-SAVE-071
#[test]
fn replacing_a_manual_save_keeps_its_name_and_is_atomic() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    w.queue(kinded(Slot::NewManual, p, 1.0)).unwrap();
    let path = drain(&mut w, &mut pool)[0].result.clone().unwrap();
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let seq = |path: &std::path::Path| {
        decode_save(&std::fs::read(path).unwrap(), &build())
            .unwrap()
            .listing
            .sequence
    };
    let before = seq(&path);
    w.queue(kinded(Slot::Manual(name.clone()), p, 2.0)).unwrap();
    let again = drain(&mut w, &mut pool)[0].result.clone().unwrap();
    assert_eq!(again, path);
    assert!(seq(&path) > before);
    // Writes cut off at 100 points always leave one loadable file at that path.
    let size = std::fs::metadata(&path).unwrap().len() as usize;
    for i in 0..100 {
        *w.hooks.fail_after.lock().unwrap() = Some(i * size / 100);
        w.queue(kinded(Slot::Manual(name.clone()), p, 3.0)).unwrap();
        drain(&mut w, &mut pool);
        assert_eq!(spot(&path), 2.0);
    }
}

fn listing_thumbnail(path: &std::path::Path) -> Option<crate::savefile::Thumbnail> {
    decode_save(&std::fs::read(path).unwrap(), &build())
        .unwrap()
        .listing
        .thumbnail
}

// req: ENG-REN-081
#[test]
fn the_write_attaches_the_thumbnail_once_its_readback_completes() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    let thumbnails = mudwright_render::ThumbnailRequests::default();
    let mut c = capture(Slot::NewManual, p, 1.0);
    c.thumbnail = Some(thumbnails.request());
    w.queue(c).unwrap();
    w.pump(&mut pool);
    // The frame's readback completes after the write started waiting for it.
    let (w_, h) = mudwright_render::THUMBNAIL_SIZE;
    thumbnails.serve_without_gpu(&vec![90; (w_ * h * 4) as usize]);
    let reports = drain(&mut w, &mut pool);
    let path = reports[0].result.as_ref().unwrap();
    let thumbnail = listing_thumbnail(path).expect("the save has its thumbnail");
    assert_eq!(thumbnail.format, mudwright_render::THUMBNAIL_FORMAT);
    assert!(thumbnail.bytes.starts_with(b"\x89PNG"));
}

// req: ENG-REN-081
#[test]
fn a_readback_delayed_to_150_ms_writes_the_save_without_a_thumbnail() {
    let dir = Dir::new();
    let mut w = writer(&dir, 3);
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(2);
    let p = new_playthrough();
    let thumbnails = mudwright_render::ThumbnailRequests::default();
    thumbnails.delay_readback(Duration::from_millis(150));
    let mut c = capture(Slot::NewManual, p, 2.0);
    c.thumbnail = Some(thumbnails.request());
    let (w_, h) = mudwright_render::THUMBNAIL_SIZE;
    thumbnails.serve_without_gpu(&vec![90; (w_ * h * 4) as usize]);
    w.queue(c).unwrap();
    let reports = drain(&mut w, &mut pool);
    let path = reports[0].result.as_ref().unwrap();
    assert_eq!(spot(path), 2.0, "the save is written");
    assert_eq!(listing_thumbnail(path), None);
}
