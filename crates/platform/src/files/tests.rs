use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-files-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// req: ENG-SAVE-019
#[test]
fn the_bytes_are_flushed_before_the_rename() {
    let dir = Dir::new();
    let target = dir.0.join("quick");
    std::fs::write(&target, b"old").unwrap();
    let mut steps = Vec::new();
    replace_file(&target, b"new save", &mut |s| steps.push(s), None).unwrap();
    let tmp = temporary_path(&target);
    let mut expected = vec![
        ReplaceStep::Written(tmp.clone()),
        ReplaceStep::Flushed(tmp),
        ReplaceStep::Renamed(target.clone()),
    ];
    if cfg!(unix) {
        expected.push(ReplaceStep::DirectoryFlushed(dir.0.clone()));
    }
    assert_eq!(steps, expected);
    assert_eq!(std::fs::read(&target).unwrap(), b"new save");
}

// req: ENG-SAVE-062
#[test]
fn a_failed_write_leaves_only_the_previous_file() {
    let dir = Dir::new();
    let target = dir.0.join("auto-1");
    std::fs::write(&target, b"previous").unwrap();
    assert!(replace_file(&target, b"a long new save", &mut |_| {}, Some(4)).is_err());
    let names: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["auto-1"]);
    assert_eq!(std::fs::read(&target).unwrap(), b"previous");
}
