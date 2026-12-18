//! Archive mods over the size limits fail before their decoded size is allocated (ENG-MOD-023).
//! A binary of its own, so the counting allocator sees only this test.

use std::path::PathBuf;

use mudwright_assets::archive::{Archive, ZipEntry, write_zip};
use mudwright_content::mods::{MANIFEST, ModError, scan_mod_dirs};
use mudwright_platform::{CountingAllocator, allocated, peak_allocated, reset_peak};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Writes bits least significant first, as deflate does.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    bit: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for i in 0..count {
            if self.bit == 0 {
                self.out.push(0);
            }
            if value >> i & 1 != 0 {
                *self.out.last_mut().unwrap() |= 1 << self.bit;
            }
            self.bit = (self.bit + 1) % 8;
        }
    }

    /// A Huffman code, which deflate writes most significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        for i in (0..len).rev() {
            self.put(code >> i & 1, 1);
        }
    }
}

/// A raw deflate stream of more than `size` zero bytes: one fixed-Huffman block of a literal
/// zero and then copies of 258 bytes at distance 1, 13 bits each.
fn zeros_stream(size: u64) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(1, 1);
    bits.put(1, 2);
    bits.code(0x30, 8);
    for _ in 0..size / 258 + 1 {
        bits.code(0xC0 + (285 - 280), 8);
        bits.code(0, 5);
    }
    bits.code(0, 7);
    bits.out
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// req: ENG-MOD-023
#[test]
fn zip_bombs_fail_naming_the_file_without_allocating_their_size() {
    let dir = Dir(std::env::temp_dir().join(format!("mudwright-bombs-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let manifest = b"id = \"bomb\"\nname = \"Bomb\"\nversion = \"1\"\n";

    // Declares 1 TiB uncompressed.
    let mut declared = ZipEntry::stored("textures/big.png", b"tiny");
    declared.size = 1 << 40;
    let declares = dir.0.join("declares.zip");
    std::fs::write(
        &declares,
        write_zip(&[ZipEntry::stored(MANIFEST, manifest), declared]),
    )
    .unwrap();

    // Declares 1 KiB for an entry that inflates past 1 GiB.
    let mut inflates = ZipEntry::stored(MANIFEST, manifest);
    inflates.method = 8;
    inflates.data = zeros_stream(1 << 30);
    inflates.size = 1024;
    let lies = dir.0.join("lies.zip");
    std::fs::write(&lies, write_zip(&[inflates])).unwrap();

    let before = allocated();
    reset_peak();
    let scan = scan_mod_dirs(std::slice::from_ref(&dir.0), &[]);
    let rise = peak_allocated().saturating_sub(before);
    assert!(rise < 64 << 20, "peak RAM rose by {rise} bytes");

    for (path, entry, problem) in [
        (&declares, "textures/big.png", "per file"),
        (&lies, MANIFEST, "inflates past"),
    ] {
        let m = scan.mods.iter().find(|m| &m.location == path).unwrap();
        let error = m.manifest.as_ref().unwrap_err();
        assert!(
            matches!(error, ModError::Files { path: p, .. } if p == path),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains(&format!("`{entry}`")), "{text}");
        assert!(text.contains(problem), "{text}");
    }

    // A content file that declares 1 KiB and inflates past 1 GiB, read as the cook reads it:
    // with its declared size as the cap.
    let mut texture = ZipEntry::stored("textures/big.png", b"");
    texture.method = 8;
    texture.data = zeros_stream(1 << 30);
    texture.size = 1024;
    let cooked = dir.0.join("cooked.zip");
    std::fs::write(
        &cooked,
        write_zip(&[ZipEntry::stored(MANIFEST, manifest), texture]),
    )
    .unwrap();
    let archive = Archive::open(&cooked).unwrap();
    let declared = archive.size("textures/big.png").unwrap();
    let before = allocated();
    reset_peak();
    let read = archive.read("textures/big.png", declared);
    let rise = peak_allocated().saturating_sub(before);
    assert!(rise < 64 << 20, "peak RAM rose by {rise} bytes");
    let text = read.unwrap_err().to_string();
    assert!(text.contains("`textures/big.png`"), "{text}");
}
