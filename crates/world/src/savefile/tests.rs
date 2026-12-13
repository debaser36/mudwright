use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_core::serial::FieldType;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-savefile-{}-{}",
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

fn build() -> BuildInfo {
    BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 4,
        oldest_supported: 3,
    }
}

fn save(body_len: usize) -> SaveFile {
    SaveFile {
        game_id: "testgame".to_owned(),
        save_version: 4,
        listing: Listing {
            playthrough: [7; 16],
            kind: SaveKind::Auto,
            sequence: 12,
            made_at: 1_800_000_000,
            played: 3_600,
            build: "0.1.0".to_owned(),
            game_value: b"chapter 2".to_vec(),
            thumbnail: Some(Thumbnail {
                format: "png".to_owned(),
                bytes: vec![1, 2, 3],
            }),
        },
        mods: vec![SavedMod {
            id: "lanterns".to_owned(),
            version: "1.2".to_owned(),
        }],
        schema: vec![SchemaEntry {
            category: SchemaCategory::Component,
            name: "health".to_owned(),
            ty: FieldType::Struct(vec![("current".to_owned(), FieldType::F32)]),
        }],
        // Varied bytes, so the body doesn't compress to nothing.
        body: (0..body_len).map(|i| (i * 7 % 251) as u8).collect(),
    }
}

/// The byte ranges of the parts: header, listing, mods, schema, first block.
fn layout(bytes: &[u8]) -> Vec<(usize, usize)> {
    let game = 8;
    let header_len = 8 + 4 + 4 + game + 4 + 8 + 4;
    let mut out = vec![(0, header_len)];
    let mut at = header_len + 8;
    for _ in 0..3 {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        out.push((at + 4, at + 4 + len));
        at += 4 + len + 8;
    }
    let stored = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    out.push((at + 16, at + 16 + stored));
    out
}

#[test]
fn a_save_round_trips_across_several_blocks() {
    let s = save(BLOCK_SIZE * 2 + 1000);
    let (bytes, warning) = encode_save(&s);
    assert!(warning.is_none());
    assert_eq!(decode_save(&bytes, &build()).unwrap(), s);
}

// req: ENG-SAVE-013, ENG-SAVE-059, ENG-SAVE-025
#[test]
fn versions_and_the_game_id_are_checked_naming_both() {
    let mut old = save(10);
    old.save_version = 2;
    let e = decode_save(&encode_save(&old).0, &build()).unwrap_err();
    assert!(e.detail.contains('2') && e.detail.contains('3'), "{e}");
    assert_eq!(e.problem, SaveProblem::TooOld);
    let mut new = save(10);
    new.save_version = 5;
    let e = decode_save(&encode_save(&new).0, &build()).unwrap_err();
    assert!(e.detail.contains('5') && e.detail.contains('4'), "{e}");
    assert_eq!(e.problem, SaveProblem::Newer);
    // A newer container version: the header is rewritten and re-signed.
    let (mut bytes, _) = encode_save(&save(10));
    bytes[8..12].copy_from_slice(&(CONTAINER_VERSION + 1).to_le_bytes());
    let (start, end) = layout(&bytes)[0];
    let sum = checksum(&bytes[start..end]);
    bytes[end..end + 8].copy_from_slice(&sum.to_le_bytes());
    let e = decode_save(&bytes, &build()).unwrap_err();
    assert!(
        e.detail.contains(&(CONTAINER_VERSION + 1).to_string())
            && e.detail.contains(&CONTAINER_VERSION.to_string()),
        "{e}"
    );
    assert_eq!(e.problem, SaveProblem::Newer);
    let mut other = save(10);
    other.game_id = "othergame".to_owned();
    let e = decode_save(&encode_save(&other).0, &build()).unwrap_err();
    assert!(
        e.detail.contains("othergame") && e.detail.contains("testgame"),
        "{e}"
    );
    assert_eq!(e.problem, SaveProblem::OtherGame);
}

// req: ENG-SAVE-060
#[test]
fn a_wrong_magic_number_or_any_damaged_part_fails() {
    let (bytes, _) = encode_save(&save(5000));
    let mut magic = bytes.clone();
    magic[0] ^= 1;
    let e = decode_save(&magic, &build()).unwrap_err();
    assert!(e.detail.contains("magic"), "{e}");
    assert_eq!(e.problem, SaveProblem::NotASave);
    for (i, (start, end)) in layout(&bytes).into_iter().enumerate() {
        let mut damaged = bytes.clone();
        let at = start + 8.min(end - start - 1);
        damaged[at] ^= 0x40;
        let e = decode_save(&damaged, &build()).unwrap_err();
        assert_eq!(e.problem, SaveProblem::Damaged, "part {i}: {e}");
    }
}

// req: ENG-SAVE-046
#[test]
fn a_truncated_body_fails() {
    let s = save(BLOCK_SIZE + 500);
    let (bytes, _) = encode_save(&s);
    let (_, first_end) = layout(&bytes)[4];
    // Cut within the first block, and exactly at its end.
    for cut in [first_end - 10, first_end] {
        let e = decode_save(&bytes[..cut], &build()).unwrap_err();
        assert!(!e.detail.is_empty());
        assert_eq!(e.problem, SaveProblem::Damaged);
    }
}

// req: ENG-SAVE-048
#[test]
fn a_listing_past_its_limit_loses_the_thumbnail_with_a_warning() {
    let mut s = save(100);
    s.listing.thumbnail = Some(Thumbnail {
        format: "png".to_owned(),
        bytes: vec![9; 1 << 20],
    });
    let (bytes, warning) = encode_save(&s);
    assert!(warning.is_some_and(|w| w.contains("thumbnail")));
    let back = decode_save(&bytes, &build()).unwrap();
    assert_eq!(back.listing.thumbnail, None);
    assert_eq!(back.body, s.body);
}

// req: ENG-SAVE-018
#[test]
fn the_listing_reads_without_the_body() {
    let dir = Dir::new();
    let (bytes, _) = encode_save(&save(200_000));
    // Only the header, listing, and nothing of the body: the listing still reads.
    let (_, listing_end) = layout(&bytes)[1];
    let path = dir.0.join("auto-1");
    std::fs::write(&path, &bytes[..listing_end + 8]).unwrap();
    let (header, listing) = read_listing(&path, &build()).unwrap();
    assert_eq!((header.save_version, listing.sequence), (4, 12));
    // A save with a corrupted body still lists, and the check rejects it.
    let mut damaged = bytes.clone();
    let (start, _) = layout(&bytes)[4];
    damaged[start + 3] ^= 1;
    std::fs::write(&path, &damaged).unwrap();
    assert!(read_listing(&path, &build()).is_ok());
    assert!(decode_save(&damaged, &build()).is_err());
}

// req: ENG-SAVE-014
#[test]
fn encoding_is_stable_byte_for_byte() {
    // A golden file encoded once; every OS must produce and read the same bytes.
    let golden: &[u8] = include_bytes!("golden.save");
    let (bytes, _) = encode_save(&save(3000));
    assert_eq!(bytes, golden, "the encoding changed or differs on this OS");
    assert_eq!(decode_save(golden, &build()).unwrap(), save(3000));
}
