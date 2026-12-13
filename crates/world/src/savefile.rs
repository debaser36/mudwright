//! The save file container (ENG-SAVE, File format): a header, the listing, the mods, the
//! schema table, and the body in compressed, checked file blocks. Every part has its own
//! checksum, so a save list reads the header and listing alone, and the save check verifies
//! everything.

use std::fmt;
use std::io::Read;
use std::path::Path;

use mudwright_core::serial::{FieldType, Reader, encode_type};
use twox_hash::XxHash3_64;

/// The first bytes of every save.
pub const MAGIC: [u8; 8] = *b"MWSAVE\r\n";
/// The container's version, set by the engine.
pub const CONTAINER_VERSION: u32 = 1;
/// The largest file block, before compression.
pub const BLOCK_SIZE: usize = 1 << 20;
/// The largest listing; past it the thumbnail is dropped (ENG-SAVE-048).
pub const LISTING_LIMIT: usize = 256 << 10;
/// The largest value a game puts in a listing.
pub const GAME_VALUE_LIMIT: usize = 16 << 10;

/// The kind of a save, which decides its slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SaveKind {
    Manual,
    Quick,
    Auto,
}

/// A thumbnail: the game's bytes with a format tag, stored uninterpreted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    /// The format tag.
    pub format: String,
    /// The bytes.
    pub bytes: Vec<u8>,
}

/// What a save list shows (ENG-SAVE, Save files and slots).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The playthrough: 128 random bits from the OS.
    pub playthrough: [u8; 16],
    /// The kind.
    pub kind: SaveKind,
    /// One above the highest in its playthrough, assigned at capture.
    pub sequence: u64,
    /// When it was made, in seconds since the Unix epoch.
    pub made_at: u64,
    /// The time played, in seconds.
    pub played: u64,
    /// The build that made it.
    pub build: String,
    /// A small value the game defines.
    pub game_value: Vec<u8>,
    /// An optional thumbnail.
    pub thumbnail: Option<Thumbnail>,
}

/// What a build expects of a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    /// The game's ID.
    pub game_id: String,
    /// The game's current save version.
    pub save_version: u32,
    /// The oldest save version it still loads.
    pub oldest_supported: u32,
}

/// A save's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The container version.
    pub container_version: u32,
    /// The game's ID.
    pub game_id: String,
    /// The game's save version.
    pub save_version: u32,
    /// The uncompressed body's length.
    pub body_len: u64,
    /// The number of file blocks.
    pub blocks: u32,
}

/// What the schema table says of one saved type.
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaEntry {
    /// Component, resource, or effect type.
    pub category: SchemaCategory,
    /// The registered name.
    pub name: String,
    /// Its fields.
    pub ty: FieldType,
}

/// What a schema entry describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SchemaCategory {
    Component,
    Resource,
    Effect,
}

/// A mod active when the save was made, in load order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedMod {
    /// The mod ID.
    pub id: String,
    /// Its version.
    pub version: String,
}

/// A whole save.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveFile {
    /// The header's game ID and save version; the rest of the header follows from the body.
    pub game_id: String,
    /// The game's save version.
    pub save_version: u32,
    /// The listing.
    pub listing: Listing,
    /// The active mods.
    pub mods: Vec<SavedMod>,
    /// The schema table.
    pub schema: Vec<SchemaEntry>,
    /// The uncompressed body.
    pub body: Vec<u8>,
}

/// Why a save can't be read or loaded, as the player is told it: a screen shows the
/// problem's text key, and the detail goes to the log (ENG-LOC-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SaveProblem {
    /// The file can't be opened or read.
    Unreadable,
    /// The file isn't a save.
    NotASave,
    /// The save is cut off, fails a checksum, or holds data its format doesn't allow.
    Damaged,
    /// The save belongs to another game.
    OtherGame,
    /// The save comes from a newer build.
    Newer,
    /// The save's version is older than the oldest this build loads.
    TooOld,
    /// The region the save was made in no longer exists.
    RegionGone,
    /// A migration step failed.
    MigrationFailed,
    /// The game's code or setup keeps the save from being written or loaded, such as a type
    /// without a schema or saving not enabled.
    Internal,
}

/// Why a save can't be written, read, or loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveError {
    /// What the player is told.
    pub problem: SaveProblem,
    /// What went wrong, in English, for the log.
    pub detail: String,
}

impl SaveError {
    /// An error of `problem` with its detail.
    pub fn new(problem: SaveProblem, detail: impl Into<String>) -> Self {
        Self {
            problem,
            detail: detail.into(),
        }
    }

    /// A damaged save's error.
    pub fn damaged(detail: impl Into<String>) -> Self {
        Self::new(SaveProblem::Damaged, detail)
    }
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

fn err(m: impl Into<String>) -> SaveError {
    SaveError::damaged(m)
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_u32(out, u32::try_from(b.len()).unwrap_or(u32::MAX));
    out.extend_from_slice(b);
}

fn checksum(b: &[u8]) -> u64 {
    XxHash3_64::oneshot(b)
}

/// Appends a part: its length, its bytes, and their checksum.
fn put_part(out: &mut Vec<u8>, part: &[u8]) {
    put_bytes(out, part);
    put_u64(out, checksum(part));
}

fn encode_listing(l: &Listing, thumbnail: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&l.playthrough);
    out.push(match l.kind {
        SaveKind::Manual => 0,
        SaveKind::Quick => 1,
        SaveKind::Auto => 2,
    });
    put_u64(&mut out, l.sequence);
    put_u64(&mut out, l.made_at);
    put_u64(&mut out, l.played);
    put_bytes(&mut out, l.build.as_bytes());
    put_bytes(&mut out, &l.game_value);
    match l.thumbnail.as_ref().filter(|_| thumbnail) {
        Some(t) => {
            out.push(1);
            put_bytes(&mut out, t.format.as_bytes());
            put_bytes(&mut out, &t.bytes);
        }
        None => out.push(0),
    }
    out
}

/// Encodes a save. A listing past its limit loses its thumbnail, which the returned
/// warning reports (ENG-SAVE-048).
///
/// # Panics
///
/// If the game's listing value passes its limit, which is a bug.
pub fn encode_save(save: &SaveFile) -> (Vec<u8>, Option<String>) {
    assert!(
        save.listing.game_value.len() <= GAME_VALUE_LIMIT,
        "a save listing's game value is {} bytes, over the limit of {GAME_VALUE_LIMIT}",
        save.listing.game_value.len()
    );
    let mut warning = None;
    let mut listing = encode_listing(&save.listing, true);
    if listing.len() > LISTING_LIMIT {
        listing = encode_listing(&save.listing, false);
        warning = Some(format!(
            "the save's listing would be {} bytes, over {LISTING_LIMIT}; it is written without its thumbnail",
            encode_listing(&save.listing, true).len()
        ));
    }
    let mut mods = Vec::new();
    put_u32(
        &mut mods,
        u32::try_from(save.mods.len()).unwrap_or(u32::MAX),
    );
    for m in &save.mods {
        put_bytes(&mut mods, m.id.as_bytes());
        put_bytes(&mut mods, m.version.as_bytes());
    }
    let mut schema = Vec::new();
    put_u32(
        &mut schema,
        u32::try_from(save.schema.len()).unwrap_or(u32::MAX),
    );
    for e in &save.schema {
        schema.push(e.category as u8);
        put_bytes(&mut schema, e.name.as_bytes());
        encode_type(&e.ty, &mut schema);
    }
    let blocks: Vec<&[u8]> = save.body.chunks(BLOCK_SIZE).collect();
    let mut header = Vec::new();
    header.extend_from_slice(&MAGIC);
    put_u32(&mut header, CONTAINER_VERSION);
    put_bytes(&mut header, save.game_id.as_bytes());
    put_u32(&mut header, save.save_version);
    put_u64(&mut header, save.body.len() as u64);
    put_u32(&mut header, u32::try_from(blocks.len()).unwrap_or(u32::MAX));
    let mut out = Vec::new();
    out.extend_from_slice(&header);
    put_u64(&mut out, checksum(&header));
    put_part(&mut out, &listing);
    put_part(&mut out, &mods);
    put_part(&mut out, &schema);
    for block in blocks {
        let stored =
            ruzstd::encoding::compress_to_vec(block, ruzstd::encoding::CompressionLevel::Fastest);
        put_u32(&mut out, u32::try_from(stored.len()).unwrap_or(u32::MAX));
        put_u32(&mut out, u32::try_from(block.len()).unwrap_or(u32::MAX));
        put_u64(&mut out, checksum(&stored));
        out.extend_from_slice(&stored);
    }
    (out, warning)
}

/// Reads from a byte source, failing cleanly where it ends.
struct Bytes<'a> {
    b: &'a [u8],
}

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8], SaveError> {
        if self.b.len() < n {
            return Err(err(format!("the save ends inside its {what}")));
        }
        let (h, r) = self.b.split_at(n);
        self.b = r;
        Ok(h)
    }
    fn u32(&mut self, what: &str) -> Result<u32, SaveError> {
        let b = self.take(4, what)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self, what: &str) -> Result<u64, SaveError> {
        let b = self.take(8, what)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }
    fn bytes(&mut self, what: &str) -> Result<&'a [u8], SaveError> {
        let n = self.u32(what)? as usize;
        self.take(n, what)
    }
    fn string(&mut self, what: &str) -> Result<String, SaveError> {
        String::from_utf8(self.bytes(what)?.to_vec())
            .map_err(|_| err(format!("the save's {what} holds bad text")))
    }
    fn part(&mut self, what: &str) -> Result<&'a [u8], SaveError> {
        let part = self.bytes(what)?;
        let sum = self.u64(what)?;
        if checksum(part) != sum {
            return Err(err(format!("the save's {what} fails its checksum")));
        }
        Ok(part)
    }
}

fn parse_header(r: &mut Bytes<'_>) -> Result<Header, SaveError> {
    let start = r.b;
    if r.take(8, "header")? != MAGIC {
        return Err(SaveError::new(
            SaveProblem::NotASave,
            "the file isn't a save: its magic number is wrong",
        ));
    }
    let container_version = r.u32("header")?;
    let game_id = r.string("header")?;
    let save_version = r.u32("header")?;
    let body_len = r.u64("header")?;
    let blocks = r.u32("header")?;
    let len = start.len() - r.b.len();
    let sum = r.u64("header")?;
    if checksum(&start[..len]) != sum {
        return Err(err("the save's header fails its checksum"));
    }
    Ok(Header {
        container_version,
        game_id,
        save_version,
        body_len,
        blocks,
    })
}

fn parse_listing(part: &[u8]) -> Result<Listing, SaveError> {
    let mut r = Bytes { b: part };
    let mut playthrough = [0u8; 16];
    playthrough.copy_from_slice(r.take(16, "listing")?);
    let kind = match r.take(1, "listing")?[0] {
        0 => SaveKind::Manual,
        1 => SaveKind::Quick,
        2 => SaveKind::Auto,
        k => return Err(err(format!("the save's listing names kind {k}"))),
    };
    let sequence = r.u64("listing")?;
    let made_at = r.u64("listing")?;
    let played = r.u64("listing")?;
    let build = r.string("listing")?;
    let game_value = r.bytes("listing")?.to_vec();
    let thumbnail = match r.take(1, "listing")?[0] {
        0 => None,
        _ => Some(Thumbnail {
            format: r.string("listing")?,
            bytes: r.bytes("listing")?.to_vec(),
        }),
    };
    Ok(Listing {
        playthrough,
        kind,
        sequence,
        made_at,
        played,
        build,
        game_value,
        thumbnail,
    })
}

/// Checks a save's versions against the build: neither may be newer, nor the game save
/// version older than the oldest supported, and the game ID must match.
fn check_versions(h: &Header, build: &BuildInfo) -> Result<(), SaveError> {
    if h.game_id != build.game_id {
        return Err(SaveError::new(
            SaveProblem::OtherGame,
            format!(
                "the save belongs to the game `{}`, not `{}`",
                h.game_id, build.game_id
            ),
        ));
    }
    if h.container_version > CONTAINER_VERSION {
        return Err(SaveError::new(
            SaveProblem::Newer,
            format!(
                "the save's container version {} is newer than this build's {CONTAINER_VERSION}",
                h.container_version
            ),
        ));
    }
    if h.save_version > build.save_version {
        return Err(SaveError::new(
            SaveProblem::Newer,
            format!(
                "the save's version {} is newer than this build's {}",
                h.save_version, build.save_version
            ),
        ));
    }
    if h.save_version < build.oldest_supported {
        return Err(SaveError::new(
            SaveProblem::TooOld,
            format!(
                "the save's version {} is older than {}, the oldest this build loads",
                h.save_version, build.oldest_supported
            ),
        ));
    }
    Ok(())
}

/// Reads a save's header and listing alone, from the start of the file, reading no body
/// block (ENG-SAVE-018).
pub fn read_listing(path: &Path, build: &BuildInfo) -> Result<(Header, Listing), SaveError> {
    let mut file = std::fs::File::open(path).map_err(|e| {
        SaveError::new(SaveProblem::Unreadable, format!("can't open the save: {e}"))
    })?;
    // The header is small; read a generous prefix, then exactly the listing.
    let mut head = vec![0u8; 4096];
    let n = read_up_to(&mut file, &mut head)?;
    head.truncate(n);
    let mut r = Bytes { b: &head };
    let header = parse_header(&mut r)?;
    check_versions(&header, build)?;
    let mut len = [0u8; 4];
    let have = r.b.len();
    let mut listing_bytes = Vec::new();
    if have >= 4 {
        len.copy_from_slice(&r.b[..4]);
    } else {
        return Err(err("the save ends inside its listing"));
    }
    let listing_len = u32::from_le_bytes(len) as usize;
    if listing_len > LISTING_LIMIT {
        return Err(err("the save's listing is longer than its limit"));
    }
    let needed = 4 + listing_len + 8;
    listing_bytes.extend_from_slice(&r.b[..have.min(needed)]);
    if listing_bytes.len() < needed {
        let mut rest = vec![0u8; needed - listing_bytes.len()];
        let got = read_up_to(&mut file, &mut rest)?;
        if got < rest.len() {
            return Err(err("the save ends inside its listing"));
        }
        listing_bytes.extend_from_slice(&rest);
    }
    let mut lr = Bytes { b: &listing_bytes };
    let listing = parse_listing(lr.part("listing")?)?;
    Ok((header, listing))
}

fn read_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> Result<usize, SaveError> {
    let mut n = 0;
    while n < buf.len() {
        match file.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) => {
                return Err(SaveError::new(
                    SaveProblem::Unreadable,
                    format!("can't read the save: {e}"),
                ));
            }
        }
    }
    Ok(n)
}

/// The save check's first steps (ENG-SAVE, Save check and loading): verifies the magic
/// number, game ID, versions, length, block count, and every checksum, and decompresses the
/// body.
pub fn decode_save(bytes: &[u8], build: &BuildInfo) -> Result<SaveFile, SaveError> {
    let mut r = Bytes { b: bytes };
    let header = parse_header(&mut r)?;
    check_versions(&header, build)?;
    let listing = parse_listing(r.part("listing")?)?;
    let mods_part = r.part("mod list")?;
    let schema_part = r.part("schema table")?;
    let mut m = Bytes { b: mods_part };
    let n = m.u32("mod list")? as usize;
    let mut mods = Vec::new();
    for _ in 0..n.min(mods_part.len()) {
        mods.push(SavedMod {
            id: m.string("mod list")?,
            version: m.string("mod list")?,
        });
    }
    let mut s = Bytes { b: schema_part };
    let count = s.u32("schema table")? as usize;
    let mut schema = Vec::new();
    let mut rest = s.b;
    for _ in 0..count.min(schema_part.len()) {
        let mut b = Bytes { b: rest };
        let category = match b.take(1, "schema table")?[0] {
            0 => SchemaCategory::Component,
            1 => SchemaCategory::Resource,
            2 => SchemaCategory::Effect,
            c => return Err(err(format!("the schema table names category {c}"))),
        };
        let name = b.string("schema table")?;
        let mut types = Reader::new(b.b);
        let ty = types
            .field_type()
            .map_err(|e| err(format!("the schema table: {e}")))?;
        rest = types.rest();
        schema.push(SchemaEntry { category, name, ty });
    }
    // The body: exactly the declared blocks, each checked, then the declared length.
    let mut body =
        Vec::with_capacity((header.body_len as usize).min(bytes.len().saturating_mul(16)));
    for i in 0..header.blocks {
        let stored_len = r.u32("body")? as usize;
        let raw_len = r.u32("body")? as usize;
        let sum = r.u64("body")?;
        let stored = r
            .take(stored_len, "body")
            .map_err(|_| err(format!("the save is cut off in file block {i}")))?;
        if checksum(stored) != sum {
            return Err(err(format!(
                "file block {i} of the save fails its checksum"
            )));
        }
        if raw_len > BLOCK_SIZE {
            return Err(err(format!("file block {i} would decompress past 1 MiB")));
        }
        let mut raw = Vec::with_capacity(raw_len);
        ruzstd::decoding::StreamingDecoder::new(stored)
            .map_err(|e| err(format!("file block {i} doesn't decompress: {e}")))?
            .take(BLOCK_SIZE as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|e| err(format!("file block {i} doesn't decompress: {e}")))?;
        if raw.len() != raw_len {
            return Err(err(format!("file block {i} has the wrong length")));
        }
        body.extend_from_slice(&raw);
    }
    if body.len() as u64 != header.body_len {
        return Err(err(format!(
            "the save's body is {} bytes, not the {} its header declares",
            body.len(),
            header.body_len
        )));
    }
    if !r.b.is_empty() {
        return Err(err("the save has bytes after its last file block"));
    }
    Ok(SaveFile {
        game_id: header.game_id,
        save_version: header.save_version,
        listing,
        mods,
        schema,
        body,
    })
}

#[cfg(test)]
mod tests;
