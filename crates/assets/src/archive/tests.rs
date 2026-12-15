use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// A temporary file, deleted when dropped.
struct Temp(PathBuf);

impl Temp {
    fn zip(entries: &[ZipEntry]) -> Self {
        Self::bytes(&write_zip(entries))
    }

    fn bytes(bytes: &[u8]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-archive-{}-{}.zip",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn open(entries: &[ZipEntry]) -> Result<Archive, ArchiveError> {
    let temp = Temp::zip(entries);
    Archive::open(&temp.0)
}

#[test]
fn stored_and_deflated_entries_read_back() {
    let text = "id = \"m\"\n".repeat(100);
    let temp = Temp::zip(&[
        ZipEntry::stored("m/", b""),
        ZipEntry::stored("m/mod.toml", text.as_bytes()),
        ZipEntry::deflated("m/data/items.toml", text.as_bytes()),
        ZipEntry::stored("__MACOSX/m/._mod.toml", b"x"),
    ]);
    let archive = Archive::open(&temp.0).unwrap();
    assert_eq!(
        archive.files().collect::<Vec<_>>(),
        ["m/mod.toml", "m/data/items.toml", "__MACOSX/m/._mod.toml"]
    );
    assert_eq!(archive.root("mod.toml").as_deref(), Some("m/"));
    assert_eq!(archive.size("m/data/items.toml"), Some(text.len() as u64));
    for name in ["m/mod.toml", "m/data/items.toml"] {
        assert_eq!(archive.read(name, 1 << 20).unwrap(), text.as_bytes());
    }
    let missing = archive.read("m/none.toml", 1 << 20).unwrap_err();
    assert_eq!(missing.entry.as_deref(), Some("m/none.toml"));
}

#[test]
fn the_root_is_the_top_or_one_directory_holding_the_marker() {
    let at_top = open(&[
        ZipEntry::stored("mod.toml", b""),
        ZipEntry::stored("a/b.toml", b""),
    ])
    .unwrap();
    assert_eq!(at_top.root("mod.toml").as_deref(), Some(""));
    let two_dirs = open(&[
        ZipEntry::stored("a/mod.toml", b""),
        ZipEntry::stored("b/x.toml", b""),
    ])
    .unwrap();
    assert_eq!(two_dirs.root("mod.toml"), None);
    let beside_a_file = open(&[
        ZipEntry::stored("a/mod.toml", b""),
        ZipEntry::stored("readme.txt", b""),
    ])
    .unwrap();
    assert_eq!(beside_a_file.root("mod.toml"), None);
    let deeper = open(&[ZipEntry::stored("a/b/mod.toml", b"")]).unwrap();
    assert_eq!(deeper.root("mod.toml"), None);
}

// req: ENG-MOD-022
#[test]
fn every_unsafe_entry_name_fails_naming_the_entry() {
    let names: [&[u8]; 18] = [
        b"../x.toml",
        b"a/../../x.toml",
        b"/x.toml",
        b"//server/share/x.toml",
        b"C:\\x.toml",
        b"C:x.toml",
        b"a\\b.toml",
        b"a/./b.toml",
        b"a//b.toml",
        b"CON",
        b"a/con.txt",
        b"lpt1.dat",
        b"Com9",
        b"a/b.",
        b"a/b ",
        b"x\xff.toml",
        b"",
        b"aux/x.toml",
    ];
    for name in names {
        let mut entry = ZipEntry::stored("x", b"data");
        entry.name = name.to_vec();
        let error = open(&[ZipEntry::stored("mod.toml", b""), entry]).unwrap_err();
        assert_eq!(
            error.entry.as_deref(),
            Some(String::from_utf8_lossy(name).as_ref()),
            "{error}"
        );
    }
    for fine in [
        "a/b.toml",
        "a/.hidden",
        "console.toml",
        "com10.toml",
        "a/b/",
    ] {
        open(&[ZipEntry::stored(fine, b"")]).unwrap();
    }
}

// req: ENG-MOD-022
#[test]
fn links_encrypted_entries_and_case_twins_fail_naming_the_entry() {
    let mut unix_link = ZipEntry::stored("link", b"/etc");
    unix_link.external = 0o120_777 << 16;
    let mut mac_link = ZipEntry::stored("link", b"/etc");
    mac_link.made_by = 19 << 8 | 20;
    mac_link.external = 0o120_777 << 16;
    let mut reparse = ZipEntry::stored("link", b"");
    reparse.made_by = 10 << 8 | 20;
    reparse.external = 0x400;
    let mut encrypted = ZipEntry::stored("link", b"secret");
    encrypted.flags |= 1;
    for (entry, problem) in [
        (unix_link, "link"),
        (mac_link, "link"),
        (reparse, "link"),
        (encrypted, "encrypted"),
    ] {
        let error = open(&[entry]).unwrap_err();
        assert_eq!(error.entry.as_deref(), Some("link"));
        assert!(error.message.contains(problem), "{error}");
    }
    let mut dos_file = ZipEntry::stored("plain", b"");
    dos_file.made_by = 20;
    dos_file.external = 0x20;
    open(&[dos_file]).unwrap();

    let error = open(&[
        ZipEntry::stored("Data/Items.toml", b""),
        ZipEntry::stored("data/items.TOML", b""),
    ])
    .unwrap_err();
    assert_eq!(error.entry.as_deref(), Some("data/items.TOML"));
    assert!(error.message.contains("Data/Items.toml"), "{error}");
}

// req: ENG-MOD-023
#[test]
fn declared_sizes_over_the_limits_fail_on_open() {
    let mut huge = ZipEntry::stored("big.png", b"x");
    huge.size = 1 << 40;
    let error = open(&[huge]).unwrap_err();
    assert_eq!(error.entry.as_deref(), Some("big.png"));
    assert!(error.message.contains("per file"), "{error}");

    let mut over_ratio = ZipEntry::stored("ratio.bin", b"x");
    over_ratio.size = MAX_RATIO + 1;
    let error = open(&[over_ratio.clone()]).unwrap_err();
    assert_eq!(error.entry.as_deref(), Some("ratio.bin"));
    over_ratio.size = MAX_RATIO;
    open(&[over_ratio]).unwrap();

    // Five entries of 1 GiB, each within the ratio: 4 GiB passes, the fifth doesn't.
    let filler = vec![0u8; (MAX_FILE_SIZE / MAX_RATIO + 1) as usize];
    let entries: Vec<ZipEntry> = (0..5)
        .map(|i| {
            let mut e = ZipEntry::stored(&format!("{i}.bin"), &filler);
            e.size = MAX_FILE_SIZE;
            e
        })
        .collect();
    open(&entries[..4]).unwrap();
    let error = open(&entries).unwrap_err();
    assert_eq!(error.entry, None);
    assert!(error.message.contains("in total"), "{error}");
}

// req: ENG-MOD-023
#[test]
fn the_entry_limit_is_read_through_zip64() {
    let entries: Vec<ZipEntry> = (0..MAX_ENTRIES)
        .map(|i| ZipEntry::stored(&format!("{i:x}"), b""))
        .collect();
    let archive = open(&entries).unwrap();
    assert_eq!(archive.files().count(), MAX_ENTRIES as usize);
    let mut more = entries;
    more.push(ZipEntry::stored("one-more", b""));
    let error = open(&more).unwrap_err();
    assert!(error.message.contains("65537 entries"), "{error}");
}

// req: ENG-MOD-023
#[test]
fn reading_stops_at_the_limit_and_at_the_declared_size() {
    // Noise, so the entries stay within the compression ratio limit.
    let mut seed = 7u32;
    let noise: Vec<u8> = (0..100_000)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        })
        .collect();
    let temp = Temp::zip(&[
        ZipEntry::deflated("big.bin", &noise),
        {
            let mut lying = ZipEntry::deflated("lying.bin", &noise);
            lying.size = 1024;
            lying
        },
        {
            let mut bad_crc = ZipEntry::stored("crc.bin", b"abc");
            bad_crc.crc ^= 1;
            bad_crc
        },
        {
            let mut cut = ZipEntry::deflated("cut.bin", &noise);
            cut.data.truncate(cut.data.len() / 2);
            cut
        },
        {
            let mut odd = ZipEntry::stored("odd.bin", b"abc");
            odd.method = 12;
            odd
        },
    ]);
    let archive = Archive::open(&temp.0).unwrap();
    assert_eq!(archive.read("big.bin", 100_000).unwrap(), noise);
    let error = archive.read("big.bin", 99_999).unwrap_err();
    assert!(error.message.contains("over the limit"), "{error}");
    let error = archive.read("lying.bin", 1 << 30).unwrap_err();
    assert_eq!(error.entry.as_deref(), Some("lying.bin"));
    assert!(error.message.contains("inflates past"), "{error}");
    for (name, problem) in [
        ("crc.bin", "checksum"),
        ("cut.bin", ""),
        ("odd.bin", "method 12"),
    ] {
        let error = archive.read(name, 1 << 30).unwrap_err();
        assert_eq!(error.entry.as_deref(), Some(name));
        assert!(error.message.contains(problem), "{error}");
    }
}

#[test]
fn a_file_that_isnt_an_archive_fails() {
    for bytes in [&b""[..], b"PK\x05\x06 not really", &[0u8; 300]] {
        let temp = Temp::bytes(bytes);
        let error = Archive::open(&temp.0).unwrap_err();
        assert_eq!(error.entry, None);
    }
    let mut cut = write_zip(&[ZipEntry::stored("a", b"abc")]);
    cut.drain(..10);
    let temp = Temp::bytes(&cut);
    let damaged = Archive::open(&temp.0).and_then(|a| a.read("a", 10));
    assert!(damaged.is_err());
}
