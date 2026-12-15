//! A mod's PNG over the texture size limit fails before its decoded size is allocated
//! (ENG-MOD-023). A binary of its own, so the counting allocator sees only this test.

use std::path::PathBuf;

use mudwright::register_engine_asset_kinds;
use mudwright_assets::{Cooker, KindRegistry, SourceRoot};
use mudwright_platform::{CountingAllocator, allocated, peak_allocated, reset_peak};
use mudwright_terrain::testkit::rgba8;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A valid 1×1 PNG whose header then declares `width` × `height` texels, its checksum fixed.
fn png_declaring(width: u32, height: u32) -> Vec<u8> {
    let mut png = rgba8(1, 1, |_, _| [255, 0, 0, 255]);
    // The signature, then IHDR's length and type; its data starts with width and height.
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

// req: ENG-MOD-023
#[test]
fn a_png_declaring_60000_by_60000_texels_fails_naming_the_file_before_it_is_decoded() {
    let dir =
        Dir(std::env::temp_dir().join(format!("mudwright-texture-limit-{}", std::process::id())));
    let root = dir.0.join("mods/huge");
    std::fs::create_dir_all(root.join("textures")).unwrap();
    std::fs::write(
        root.join("mod.toml"),
        "id = \"huge\"\nname = \"Huge\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("textures/huge.png"),
        png_declaring(60_000, 60_000),
    )
    .unwrap();
    std::fs::write(root.join("textures/fine.png"), png_declaring(1, 1)).unwrap();
    let mut kinds = KindRegistry::new();
    register_engine_asset_kinds(&mut kinds);

    let before = allocated();
    reset_peak();
    let report = Cooker::of(&kinds, SourceRoot::folder(&root))
        .cook_into(&dir.0.join("huge.pak"))
        .unwrap();
    let rise = peak_allocated().saturating_sub(before);

    assert!(rise < 64 << 20, "peak RAM rose by {rise} bytes");
    let errors: Vec<&String> = report
        .errors
        .iter()
        .filter(|e| e.contains("huge.png"))
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", report.errors);
    assert!(errors[0].contains("60000×60000"), "{}", errors[0]);
    assert!(
        report
            .results
            .keys()
            .any(|path| path.as_str() == "textures/fine"),
        "the mod's other texture cooks: {:?}",
        report.results.keys()
    );
}
