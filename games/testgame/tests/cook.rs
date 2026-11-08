//! The test game's cook mode for data content.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-cook-{}-{}",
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

fn cook(root: &Dir, package: &std::path::Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg(mudwright::COOK_CONTENT)
        .arg(&root.0)
        .arg(package)
        .output()
        .unwrap()
}

// req: ENG-DATA-008
#[test]
fn cook_mode_with_one_invalid_entry_exits_non_zero_and_writes_no_package() {
    let root = Dir::new();
    std::fs::write(
        root.0.join("items.toml"),
        "[[item]]\nid = \"sword\"\nvalue = 10\n\n[[item]]\nid = \"shield\"\nvalue = \"heavy\"\n",
    )
    .unwrap();
    let out = Dir::new();
    let package = out.0.join("content.mwpk");
    let result = cook(&root, &package);
    assert_ne!(result.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("items.toml") && stderr.contains("shield"),
        "{stderr}"
    );
    assert!(!package.exists(), "no package is created");
    std::fs::write(&package, b"earlier").unwrap();
    assert_ne!(cook(&root, &package).status.code(), Some(0));
    assert_eq!(
        std::fs::read(&package).unwrap(),
        b"earlier",
        "the package is unchanged"
    );
    std::fs::write(
        root.0.join("items.toml"),
        "[[item]]\nid = \"sword\"\nvalue = 10\n",
    )
    .unwrap();
    let result = cook(&root, &package);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_ne!(std::fs::read(&package).unwrap(), b"earlier");
}

// req: ENG-WORLD-012
#[test]
fn cook_mode_lists_each_region_with_its_areas_and_worst_case() {
    let root = Dir::new();
    std::fs::write(
        root.0.join("world.toml"),
        "[[region]]\nid = \"vale\"\n\n[[place]]\nid = \"town\"\nregion = \"vale\"\nscenery = [{ position = [0, 0, 0], asset = \"houses.bin\" }]\n\n[[place]]\nid = \"crypt\"\nregion = \"vale\"\nload_distance = 20\nscenery = [{ position = [0, -60, 0], asset = \"bones.bin\" }]\n",
    )
    .unwrap();
    std::fs::write(root.0.join("houses.bin"), vec![0u8; 300]).unwrap();
    std::fs::write(root.0.join("bones.bin"), vec![0u8; 200]).unwrap();
    let out = Dir::new();
    let result = cook(&root, &out.0.join("content.mwpk"));
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(stdout.contains("area `town`: 300 bytes"), "{stdout}");
    assert!(stdout.contains("area `crypt`: 200 bytes"), "{stdout}");
    assert!(stdout.contains("500 bytes in crypt, town"), "{stdout}");
    assert!(
        stdout.contains("warning: the place `crypt` has a load distance of 20 m"),
        "{stdout}"
    );
}
