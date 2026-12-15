//! The archive reader (ENG-MOD, What a mod is; Untrusted mod content): reads a mod's zip file in
//! place, never unpacking it to disk. Opening an archive checks every entry's name against the
//! path rules and its declared sizes against the limits, so an archive that opens holds no entry
//! that could lead outside its root. Reading an entry stops as soon as the bytes it produces pass
//! the size it declared, whatever that declaration says.
//!
//! Only the parts of the zip format that tools write for plain archives are read: stored and
//! deflated entries, and the zip64 records for large archives. Everything else is an error.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

/// The most an archive may hold uncompressed, in total.
pub const MAX_TOTAL_SIZE: u64 = 4 << 30;
/// The most one archive entry may hold uncompressed.
pub const MAX_FILE_SIZE: u64 = 1 << 30;
/// The most entries an archive may hold.
pub const MAX_ENTRIES: u64 = 65_536;
/// The highest compression ratio an entry may declare: uncompressed bytes per compressed byte.
pub const MAX_RATIO: u64 = 200;
/// The directory tools put beside an archive's content on macOS, which finding a root ignores.
pub const MACOS_DIR: &str = "__MACOSX";

/// The largest central directory read, about 1 KiB of headers for each of the most entries.
const MAX_DIRECTORY: u64 = 64 << 20;
/// The bytes read from the archive, and inflated, per step.
const CHUNK: usize = 64 << 10;

const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const END_SIG: u32 = 0x0605_4b50;
const END64_SIG: u32 = 0x0606_4b50;
const LOCATOR_SIG: u32 = 0x0706_4b50;
const END_LEN: usize = 22;
const CENTRAL_LEN: usize = 46;
const LOCAL_LEN: usize = 30;
const ZIP64_EXTRA: u16 = 0x0001;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

/// Why an archive can't be opened, or one of its entries can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveError {
    /// The entry at fault, if the error is one entry's.
    pub entry: Option<String>,
    /// What is wrong.
    pub message: String,
}

impl ArchiveError {
    fn archive(message: impl Into<String>) -> Self {
        Self {
            entry: None,
            message: message.into(),
        }
    }

    fn entry(entry: &str, message: impl Into<String>) -> Self {
        Self {
            entry: Some(entry.to_owned()),
            message: message.into(),
        }
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.entry {
            Some(entry) => write!(f, "the entry `{entry}` {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ArchiveError {}

/// One file entry of an open archive.
#[derive(Debug, Clone)]
struct FileEntry {
    offset: u64,
    compressed: u64,
    size: u64,
    method: u16,
    crc: u32,
}

/// An open zip archive whose entries all passed the path rules and the declared limits.
#[derive(Debug)]
pub struct Archive {
    path: PathBuf,
    /// Where entry data must end: the start of the central directory.
    data_end: u64,
    files: HashMap<String, FileEntry>,
    /// The file entries' names, in archive order.
    names: Vec<String>,
}

impl Archive {
    /// Opens the archive at `path` and checks every entry (ENG-MOD-022, ENG-MOD-023).
    pub fn open(path: &Path) -> Result<Self, ArchiveError> {
        let mut file = File::open(path).map_err(|e| ArchiveError::archive(e.to_string()))?;
        let len = file
            .metadata()
            .map_err(|e| ArchiveError::archive(e.to_string()))?
            .len();
        let tail_len = len.min((END_LEN + 0xFFFF) as u64);
        let tail = read_at(&mut file, len - tail_len, tail_len)?;
        let end = find_end(&tail)
            .ok_or_else(|| ArchiveError::archive("isn't a zip archive: it has no end record"))?;
        let end_pos = len - tail_len + end as u64;
        let r = &tail[end..];
        let mut count = u64::from(le16(r, 10));
        let mut dir_size = u64::from(le32(r, 12));
        let mut dir_offset = u64::from(le32(r, 16));
        let mut dir_end = end_pos;
        if count == 0xFFFF || dir_size == 0xFFFF_FFFF || dir_offset == 0xFFFF_FFFF {
            let locator_pos = end_pos
                .checked_sub(20)
                .ok_or_else(|| ArchiveError::archive("its zip64 locator is missing"))?;
            let locator = read_at(&mut file, locator_pos, 20)?;
            if le32(&locator, 0) != LOCATOR_SIG {
                return Err(ArchiveError::archive("its zip64 locator is missing"));
            }
            let end64_pos = le64(&locator, 8);
            if end64_pos.checked_add(56).is_none_or(|e| e > locator_pos) {
                return Err(ArchiveError::archive(
                    "its zip64 end record is out of place",
                ));
            }
            let end64 = read_at(&mut file, end64_pos, 56)?;
            if le32(&end64, 0) != END64_SIG {
                return Err(ArchiveError::archive("its zip64 end record is missing"));
            }
            if le32(&end64, 16) != 0
                || le32(&end64, 20) != 0
                || le64(&end64, 24) != le64(&end64, 32)
            {
                return Err(ArchiveError::archive("spans several disks"));
            }
            count = le64(&end64, 32);
            dir_size = le64(&end64, 40);
            dir_offset = le64(&end64, 48);
            dir_end = end64_pos;
        } else if le16(r, 4) != 0 || le16(r, 6) != 0 || le16(r, 8) != le16(r, 10) {
            return Err(ArchiveError::archive("spans several disks"));
        }
        if count > MAX_ENTRIES {
            return Err(ArchiveError::archive(format!(
                "holds {count} entries, over the limit of {MAX_ENTRIES}"
            )));
        }
        if dir_size > MAX_DIRECTORY || dir_offset.checked_add(dir_size).is_none_or(|e| e > dir_end)
        {
            return Err(ArchiveError::archive("its central directory is damaged"));
        }
        let directory = read_at(&mut file, dir_offset, dir_size)?;
        let mut archive = Self {
            path: path.to_owned(),
            data_end: dir_offset,
            files: HashMap::new(),
            names: Vec::new(),
        };
        archive.read_directory(&directory, count)?;
        Ok(archive)
    }

    fn read_directory(&mut self, directory: &[u8], count: u64) -> Result<(), ArchiveError> {
        let damaged = || ArchiveError::archive("its central directory is damaged");
        let mut folded: HashMap<String, String> = HashMap::new();
        let mut total: u64 = 0;
        let mut pos = 0usize;
        for _ in 0..count {
            let h = directory.get(pos..pos + CENTRAL_LEN).ok_or_else(damaged)?;
            if le32(h, 0) != CENTRAL_SIG {
                return Err(damaged());
            }
            let made_by = le16(h, 4);
            let flags = le16(h, 8);
            let method = le16(h, 10);
            let crc = le32(h, 16);
            let mut compressed = u64::from(le32(h, 20));
            let mut size = u64::from(le32(h, 24));
            let name_len = usize::from(le16(h, 28));
            let extra_len = usize::from(le16(h, 30));
            let comment_len = usize::from(le16(h, 32));
            let external = le32(h, 38);
            let mut offset = u64::from(le32(h, 42));
            let name_start = pos + CENTRAL_LEN;
            let extra_start = name_start + name_len;
            let next = extra_start + extra_len + comment_len;
            let raw_name = directory.get(name_start..extra_start).ok_or_else(damaged)?;
            let extra = directory
                .get(extra_start..extra_start + extra_len)
                .ok_or_else(damaged)?;
            if next > directory.len() {
                return Err(damaged());
            }
            pos = next;

            let name = std::str::from_utf8(raw_name).map_err(|_| {
                ArchiveError::entry(
                    &String::from_utf8_lossy(raw_name),
                    "has a name that isn't UTF-8",
                )
            })?;
            check_name(name).map_err(|problem| ArchiveError::entry(name, problem))?;
            if flags & 0x0041 != 0 {
                return Err(ArchiveError::entry(name, "is encrypted"));
            }
            if is_link(made_by, external) {
                return Err(ArchiveError::entry(name, "is a link"));
            }
            let key = name.trim_end_matches('/').to_lowercase();
            if let Some(other) = folded.insert(key, name.to_owned()) {
                return Err(ArchiveError::entry(
                    name,
                    format!("has the same name as `{other}` when case is ignored"),
                ));
            }
            read_zip64(extra, &mut size, &mut compressed, &mut offset)
                .map_err(|problem| ArchiveError::entry(name, problem))?;
            if name.ends_with('/') {
                continue;
            }
            if size > MAX_FILE_SIZE {
                return Err(ArchiveError::entry(
                    name,
                    format!("declares {size} bytes, over the limit of {MAX_FILE_SIZE} per file"),
                ));
            }
            total += size;
            if total > MAX_TOTAL_SIZE {
                return Err(ArchiveError::archive(format!(
                    "declares more than {MAX_TOTAL_SIZE} bytes in total, over the limit"
                )));
            }
            if size > compressed.saturating_mul(MAX_RATIO) {
                return Err(ArchiveError::entry(
                    name,
                    format!(
                        "declares {size} bytes from {compressed}, over the compression ratio \
                         limit of 1:{MAX_RATIO}"
                    ),
                ));
            }
            self.files.insert(
                name.to_owned(),
                FileEntry {
                    offset,
                    compressed,
                    size,
                    method,
                    crc,
                },
            );
            self.names.push(name.to_owned());
        }
        Ok(())
    }

    /// The archive's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The names of the archive's files, in archive order, without directory entries.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    /// Whether the archive holds a file with exactly this name.
    pub fn contains(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// The uncompressed size a file declares.
    pub fn size(&self, name: &str) -> Option<u64> {
        self.files.get(name).map(|e| e.size)
    }

    /// The directory, ending in `/` or empty for the archive's root, that holds `marker`: the
    /// root if it holds `marker`, or else its one top-level directory if that holds it, ignoring
    /// [`MACOS_DIR`] (ENG-MOD, Installing and finding mods).
    pub fn root(&self, marker: &str) -> Option<String> {
        if self.contains(marker) {
            return Some(String::new());
        }
        let mut top: Option<&str> = None;
        for name in &self.names {
            let (first, rest) = name.split_once('/')?;
            if first == MACOS_DIR || rest.is_empty() {
                continue;
            }
            if top.is_some_and(|t| t != first) {
                return None;
            }
            top = Some(first);
        }
        let root = format!("{}/", top?);
        self.contains(&format!("{root}{marker}")).then_some(root)
    }

    /// Reads a file whole. A file that declares more than `limit` bytes fails before anything is
    /// allocated, and one that produces more bytes than it declared fails when it does.
    pub fn read(&self, name: &str, limit: u64) -> Result<Vec<u8>, ArchiveError> {
        let entry = self
            .files
            .get(name)
            .ok_or_else(|| ArchiveError::entry(name, "isn't in the archive"))?;
        if entry.size > limit {
            return Err(ArchiveError::entry(
                name,
                format!("declares {} bytes, over the limit of {limit}", entry.size),
            ));
        }
        let io = |e: std::io::Error| ArchiveError::entry(name, format!("can't be read: {e}"));
        let mut file = File::open(&self.path).map_err(io)?;
        let outside = || ArchiveError::entry(name, "has data outside the archive");
        if entry
            .offset
            .checked_add(LOCAL_LEN as u64)
            .is_none_or(|e| e > self.data_end)
        {
            return Err(outside());
        }
        let local = read_at(&mut file, entry.offset, LOCAL_LEN as u64)?;
        if le32(&local, 0) != LOCAL_SIG {
            return Err(ArchiveError::entry(name, "has a damaged local header"));
        }
        let start = entry.offset
            + LOCAL_LEN as u64
            + u64::from(le16(&local, 26))
            + u64::from(le16(&local, 28));
        if start
            .checked_add(entry.compressed)
            .is_none_or(|e| e > self.data_end)
        {
            return Err(outside());
        }
        file.seek(SeekFrom::Start(start)).map_err(io)?;
        let mut source = file.take(entry.compressed);
        let data = match entry.method {
            STORED => {
                if entry.compressed != entry.size {
                    return Err(ArchiveError::entry(
                        name,
                        "is stored with two different sizes",
                    ));
                }
                let mut data = Vec::new();
                source.read_to_end(&mut data).map_err(io)?;
                data
            }
            DEFLATED => inflate_entry(name, &mut source, entry.size)?,
            method => {
                return Err(ArchiveError::entry(
                    name,
                    format!("uses the compression method {method}, which isn't supported"),
                ));
            }
        };
        if data.len() as u64 != entry.size {
            return Err(ArchiveError::entry(
                name,
                format!(
                    "holds {} bytes, not the {} it declares",
                    data.len(),
                    entry.size
                ),
            ));
        }
        if crc32fast::hash(&data) != entry.crc {
            return Err(ArchiveError::entry(name, "fails its checksum"));
        }
        Ok(data)
    }
}

/// Inflates a raw deflate stream in steps, failing once the output passes `size`.
fn inflate_entry(name: &str, source: &mut impl Read, size: u64) -> Result<Vec<u8>, ArchiveError> {
    let io = |e: std::io::Error| ArchiveError::entry(name, format!("can't be read: {e}"));
    let damaged = || ArchiveError::entry(name, "has damaged compressed data");
    let mut state = InflateState::new_boxed(DataFormat::Raw);
    let mut input = vec![0u8; CHUNK];
    let mut window = vec![0u8; CHUNK];
    let mut out = Vec::new();
    let (mut at, mut have, mut drained) = (0usize, 0usize, false);
    loop {
        if at == have && !drained {
            have = source.read(&mut input).map_err(io)?;
            at = 0;
            drained = have == 0;
        }
        let r = inflate(&mut state, &input[at..have], &mut window, MZFlush::None);
        at += r.bytes_consumed;
        if (out.len() + r.bytes_written) as u64 > size {
            return Err(ArchiveError::entry(
                name,
                format!("inflates past the {size} bytes it declares"),
            ));
        }
        out.extend_from_slice(&window[..r.bytes_written]);
        match r.status {
            Ok(MZStatus::StreamEnd) => return Ok(out),
            Ok(_) | Err(MZError::Buf) => {}
            Err(_) => return Err(damaged()),
        }
        if r.bytes_consumed == 0 && r.bytes_written == 0 && (at < have || drained) {
            return Err(damaged());
        }
    }
}

/// Checks an entry's name against the path rules of ENG-MOD, Untrusted mod content.
fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("has an empty name");
    }
    if name.contains('\\') {
        return Err("has a `\\` separator");
    }
    if name.starts_with('/') {
        return Err("has an absolute path");
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err("has a drive letter");
    }
    for part in name.strip_suffix('/').unwrap_or(name).split('/') {
        match part {
            "" | "." => return Err("has an empty or `.` component"),
            ".." => return Err("has a `..` component"),
            _ if part.ends_with('.') || part.ends_with(' ') => {
                return Err("has a component that ends in a dot or a space");
            }
            _ if is_device_name(part) => return Err("has a Windows device name"),
            _ => {}
        }
    }
    Ok(())
}

/// Whether a path component names a Windows device, with or without an extension.
fn is_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let Some(number) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    else {
        return false;
    };
    matches!(
        number,
        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
    )
}

/// Whether an entry is a link: a Unix symbolic link, or a Windows reparse point.
fn is_link(made_by: u16, external: u32) -> bool {
    match made_by >> 8 {
        // Unix and macOS: the file type in the high half's mode bits.
        3 | 19 => (external >> 16) & 0o170_000 == 0o120_000,
        // MS-DOS, NTFS, and VFAT: the reparse point attribute.
        0 | 10 | 14 => external & 0x400 != 0,
        _ => false,
    }
}

/// Replaces the header fields that are 0xFFFFFFFF with the zip64 extra field's values.
fn read_zip64(
    extra: &[u8],
    size: &mut u64,
    compressed: &mut u64,
    offset: &mut u64,
) -> Result<(), &'static str> {
    const FULL: u64 = 0xFFFF_FFFF;
    if *size != FULL && *compressed != FULL && *offset != FULL {
        return Ok(());
    }
    let mut pos = 0;
    while pos + 4 <= extra.len() {
        let id = le16(extra, pos);
        let len = usize::from(le16(extra, pos + 2));
        let body = extra
            .get(pos + 4..pos + 4 + len)
            .ok_or("has a damaged extra field")?;
        pos += 4 + len;
        if id != ZIP64_EXTRA {
            continue;
        }
        let mut at = 0;
        for field in [size, compressed, offset] {
            if *field == FULL {
                if at + 8 > body.len() {
                    return Err("has a damaged zip64 field");
                }
                *field = le64(body, at);
                at += 8;
            }
        }
        return Ok(());
    }
    Err("lacks its zip64 field")
}

/// The position of the end record in the archive's tail: the last signature whose comment
/// reaches exactly to the end of the file.
fn find_end(tail: &[u8]) -> Option<usize> {
    (0..=tail.len().checked_sub(END_LEN)?).rev().find(|&i| {
        le32(tail, i) == END_SIG && i + END_LEN + usize::from(le16(tail, i + 20)) == tail.len()
    })
}

fn read_at(file: &mut File, pos: u64, len: u64) -> Result<Vec<u8>, ArchiveError> {
    let short = || ArchiveError::archive("is cut short");
    file.seek(SeekFrom::Start(pos)).map_err(|_| short())?;
    let mut data = Vec::new();
    file.take(len).read_to_end(&mut data).map_err(|_| short())?;
    if data.len() as u64 != len {
        return Err(short());
    }
    Ok(data)
}

/// Callers check `at + 2 <= b.len()` first.
fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn le64(b: &[u8], at: usize) -> u64 {
    u64::from(le32(b, at)) | (u64::from(le32(b, at + 4)) << 32)
}

/// One entry for [`write_zip`], written exactly as described, false sizes included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// The name's bytes.
    pub name: Vec<u8>,
    /// The bytes as stored: compressed for a deflated entry.
    pub data: Vec<u8>,
    /// The compression method: 0 stored, 8 deflated.
    pub method: u16,
    /// The CRC-32 of the uncompressed bytes.
    pub crc: u32,
    /// The declared uncompressed size.
    pub size: u64,
    /// The general purpose flags.
    pub flags: u16,
    /// The "version made by" field, whose high byte names the host system.
    pub made_by: u16,
    /// The external attributes.
    pub external: u32,
}

impl ZipEntry {
    /// A stored entry, made on Unix as a regular file.
    pub fn stored(name: &str, data: &[u8]) -> Self {
        Self {
            name: name.as_bytes().to_vec(),
            data: data.to_vec(),
            method: STORED,
            crc: crc32fast::hash(data),
            size: data.len() as u64,
            flags: 0x0800,
            made_by: 3 << 8 | 20,
            external: 0o100_644 << 16,
        }
    }

    /// A deflated entry, made on Unix as a regular file.
    pub fn deflated(name: &str, data: &[u8]) -> Self {
        Self {
            data: miniz_oxide::deflate::compress_to_vec(data, 6),
            method: DEFLATED,
            ..Self::stored(name, data)
        }
    }
}

/// Writes a zip archive of `entries`, with zip64 records where its sizes or count need them: for
/// tests, and for tools that pack a mod.
pub fn write_zip(entries: &[ZipEntry]) -> Vec<u8> {
    const FULL: u64 = 0xFFFF_FFFF;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for e in entries {
        let offset = out.len() as u64;
        let compressed = e.data.len() as u64;
        let mut extra = Vec::new();
        for value in [e.size, compressed, offset] {
            if value >= FULL {
                extra.extend_from_slice(&value.to_le_bytes());
            }
        }
        let mut zip64 = Vec::new();
        if !extra.is_empty() {
            zip64.extend_from_slice(&ZIP64_EXTRA.to_le_bytes());
            zip64.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            zip64.extend_from_slice(&extra);
        }
        let field = |v: u64| (v.min(FULL) as u32).to_le_bytes();
        // Local header.
        out.extend_from_slice(&LOCAL_SIG.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&e.flags.to_le_bytes());
        out.extend_from_slice(&e.method.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0x21, 0]);
        out.extend_from_slice(&e.crc.to_le_bytes());
        out.extend_from_slice(&field(compressed));
        out.extend_from_slice(&field(e.size));
        out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&e.name);
        out.extend_from_slice(&e.data);
        // Central directory header.
        central.extend_from_slice(&CENTRAL_SIG.to_le_bytes());
        central.extend_from_slice(&e.made_by.to_le_bytes());
        central.extend_from_slice(&45u16.to_le_bytes());
        central.extend_from_slice(&e.flags.to_le_bytes());
        central.extend_from_slice(&e.method.to_le_bytes());
        central.extend_from_slice(&[0, 0, 0x21, 0]);
        central.extend_from_slice(&e.crc.to_le_bytes());
        central.extend_from_slice(&field(compressed));
        central.extend_from_slice(&field(e.size));
        central.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        central.extend_from_slice(&(zip64.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 6]);
        central.extend_from_slice(&e.external.to_le_bytes());
        central.extend_from_slice(&field(offset));
        central.extend_from_slice(&e.name);
        central.extend_from_slice(&zip64);
    }
    let dir_offset = out.len() as u64;
    let dir_size = central.len() as u64;
    let count = entries.len() as u64;
    out.extend_from_slice(&central);
    let big = count >= 0xFFFF || dir_offset >= FULL || dir_size >= FULL;
    if big {
        let end64 = out.len() as u64;
        out.extend_from_slice(&END64_SIG.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&dir_size.to_le_bytes());
        out.extend_from_slice(&dir_offset.to_le_bytes());
        out.extend_from_slice(&LOCATOR_SIG.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&end64.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
    }
    let count16 = if big { 0xFFFF } else { count as u16 };
    out.extend_from_slice(&END_SIG.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&count16.to_le_bytes());
    out.extend_from_slice(&count16.to_le_bytes());
    out.extend_from_slice(&(if big { FULL } else { dir_size } as u32).to_le_bytes());
    out.extend_from_slice(&(if big { FULL } else { dir_offset } as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests;
