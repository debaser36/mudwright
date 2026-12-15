//! Packages: archives of cooked assets, addressable by asset ID through a table of contents,
//! stacked so later packages override earlier ones (ENG-ASSET, Packages; Background loading).
//!
//! The format is cooked output and versioned as a whole:
//!
//! ```text
//! header   magic "MWPK", format version u32, TOC offset u64, TOC length u64, TOC XXH3 u64
//! blocks   each part of each asset, split into blocks of at most 1 MiB, zstd-compressed
//! TOC      the entries, sorted by asset ID
//! ```
//!
//! Every number is little-endian. Each block carries the XXH3 of its stored bytes, checked
//! before the block is decompressed, so corrupt data never reaches a load function.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mudwright_core::{Classify, Severity};
use twox_hash::XxHash3_64;

use crate::identity::{AssetId, IdMap};

/// The package and block format version; a package of another version isn't read.
pub const FORMAT_VERSION: u32 = 1;
/// The largest raw size of one stored block.
pub const BLOCK_SIZE: usize = 1 << 20;
const MAGIC: &[u8; 4] = b"MWPK";
const HEADER: u64 = 4 + 4 + 8 + 8 + 8;

/// An asset kind, by the XXH3 of its registered name, low 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KindId(pub u32);

impl KindId {
    /// The ID of a kind name.
    pub fn of(name: &str) -> Self {
        Self(XxHash3_64::oneshot(name.as_bytes()) as u32)
    }
}

/// One cooked asset, as the cooker hands it to the package writer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookedAsset {
    /// The asset ID.
    pub id: AssetId,
    /// The logical path or sub-asset reference, for reports.
    pub name: String,
    /// The kind.
    pub kind: KindId,
    /// The parts: the base part first, then the detail parts.
    pub parts: Vec<Vec<u8>>,
    /// The assets its base part needs.
    pub dependencies: Vec<AssetId>,
    /// For a file-level asset: the IDs of the file's sub-assets.
    pub sub_assets: Vec<AssetId>,
    /// Whether it is a file-level asset, which hides the sub-assets of the same file that
    /// earlier packages list.
    pub file_level: bool,
}

/// One stored block of a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    /// Where it starts in the package.
    pub offset: u64,
    /// Its stored, compressed size.
    pub stored: u32,
    /// Its raw size.
    pub raw: u32,
    /// The XXH3 of its stored bytes.
    pub checksum: u64,
}

/// One part of an entry: its raw size and blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The raw size, which a subsystem reads before it asks for the part.
    pub size: u64,
    /// The blocks, in order.
    pub blocks: Vec<Block>,
}

impl Part {
    /// The stored size of all its blocks.
    pub fn stored_size(&self) -> u64 {
        self.blocks.iter().map(|b| u64::from(b.stored)).sum()
    }
}

/// A table-of-contents entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The asset ID.
    pub id: AssetId,
    /// The logical path or sub-asset reference.
    pub name: String,
    /// The kind.
    pub kind: KindId,
    /// The parts, base first.
    pub parts: Vec<Part>,
    /// The dependencies of the base part.
    pub dependencies: Vec<AssetId>,
    /// A file-level entry's sub-assets.
    pub sub_assets: Vec<AssetId>,
    /// Whether it is a file-level asset.
    pub file_level: bool,
}

/// An error reading a package or a block.
#[derive(Debug)]
pub enum PackageError {
    /// The file can't be opened or read.
    Io { package: PathBuf, source: io::Error },
    /// The header or table of contents is damaged, or of another format version.
    Damaged { package: PathBuf, problem: String },
    /// A block of an asset fails its checksum or doesn't decompress.
    Corrupt { asset: String, package: PathBuf },
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { package, source } => {
                write!(f, "can't read the package {}: {source}", package.display())
            }
            Self::Damaged { package, problem } => {
                write!(f, "the package {} is damaged: {problem}", package.display())
            }
            Self::Corrupt { asset, package } => write!(
                f,
                "checksum error in the asset `{asset}` in the package {}",
                package.display()
            ),
        }
    }
}

impl std::error::Error for PackageError {}

impl Classify for PackageError {
    fn severity(&self) -> Severity {
        Severity::Recoverable
    }
}

struct Out {
    bytes: Vec<u8>,
}

impl Out {
    fn u32(&mut self, v: u32) {
        self.bytes.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.bytes.extend_from_slice(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes.extend_from_slice(s.as_bytes());
    }
    fn ids(&mut self, ids: &[AssetId]) {
        self.u32(ids.len() as u32);
        for id in ids {
            self.u64(id.0);
        }
    }
}

/// Writes a package. An asset that several lists hold, such as a texture two areas share,
/// is stored once (ENG-ASSET-007). Output is deterministic: the same assets give the same
/// bytes.
pub fn write_package(path: &Path, assets: &[CookedAsset]) -> io::Result<()> {
    let mut unique: BTreeMap<AssetId, &CookedAsset> = BTreeMap::new();
    for a in assets {
        unique.entry(a.id).or_insert(a);
    }
    let mut data = Out { bytes: Vec::new() };
    data.bytes.resize(HEADER as usize, 0);
    let mut entries = Vec::new();
    for asset in unique.values() {
        let mut parts = Vec::new();
        for part in &asset.parts {
            let mut blocks = Vec::new();
            for chunk in part.chunks(BLOCK_SIZE) {
                let stored = ruzstd::encoding::compress_to_vec(
                    chunk,
                    ruzstd::encoding::CompressionLevel::Fastest,
                );
                blocks.push(Block {
                    offset: data.bytes.len() as u64,
                    stored: stored.len() as u32,
                    raw: chunk.len() as u32,
                    checksum: XxHash3_64::oneshot(&stored),
                });
                data.bytes.extend_from_slice(&stored);
            }
            parts.push(Part {
                size: part.len() as u64,
                blocks,
            });
        }
        entries.push(Entry {
            id: asset.id,
            name: asset.name.clone(),
            kind: asset.kind,
            parts,
            dependencies: asset.dependencies.clone(),
            sub_assets: asset.sub_assets.clone(),
            file_level: asset.file_level,
        });
    }
    let mut toc = Out { bytes: Vec::new() };
    toc.u32(entries.len() as u32);
    for e in &entries {
        toc.u64(e.id.0);
        toc.str(&e.name);
        toc.u32(e.kind.0);
        toc.u32(u32::from(e.file_level));
        toc.ids(&e.dependencies);
        toc.ids(&e.sub_assets);
        toc.u32(e.parts.len() as u32);
        for p in &e.parts {
            toc.u64(p.size);
            toc.u32(p.blocks.len() as u32);
            for b in &p.blocks {
                toc.u64(b.offset);
                toc.u32(b.stored);
                toc.u32(b.raw);
                toc.u64(b.checksum);
            }
        }
    }
    let toc_offset = data.bytes.len() as u64;
    let mut header = Out { bytes: Vec::new() };
    header.bytes.extend_from_slice(MAGIC);
    header.u32(FORMAT_VERSION);
    header.u64(toc_offset);
    header.u64(toc.bytes.len() as u64);
    header.u64(XxHash3_64::oneshot(&toc.bytes));
    data.bytes[..HEADER as usize].copy_from_slice(&header.bytes);
    data.bytes.extend_from_slice(&toc.bytes);
    let mut file = File::create(path)?;
    file.write_all(&data.bytes)?;
    file.sync_all()
}

struct In<'a> {
    bytes: &'a [u8],
}

impl In<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.bytes.len() < n {
            return None;
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Some(head)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
    fn ids(&mut self) -> Option<Vec<AssetId>> {
        let n = self.u32()?;
        (0..n).map(|_| self.u64().map(AssetId)).collect()
    }
}

/// Reads exactly `buf.len()` bytes at `offset`, with a positional read.
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_exact_at(buf, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            let n = file.seek_read(&mut buf[done..], offset + done as u64)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
}

/// An open package: its table of contents in memory, its blocks read on demand.
#[derive(Debug)]
pub struct Package {
    path: PathBuf,
    file: File,
    entries: BTreeMap<AssetId, std::sync::Arc<Entry>>,
    /// Each sub-asset's file-level asset.
    files: BTreeMap<AssetId, AssetId>,
    bytes_read: AtomicU64,
}

impl Package {
    /// Opens a package, reading only its header and table of contents.
    pub fn open(path: &Path) -> Result<Self, PackageError> {
        let io = |source| PackageError::Io {
            package: path.to_path_buf(),
            source,
        };
        let damaged = |problem: &str| PackageError::Damaged {
            package: path.to_path_buf(),
            problem: problem.to_owned(),
        };
        let file = File::open(path).map_err(io)?;
        let mut head = [0u8; HEADER as usize];
        read_at(&file, &mut head, 0).map_err(|_| damaged("no header"))?;
        let mut h = In { bytes: &head };
        if h.take(4) != Some(MAGIC.as_slice()) {
            return Err(damaged("not a package"));
        }
        let version = h.u32().unwrap_or(0);
        if version != FORMAT_VERSION {
            return Err(damaged(&format!(
                "format version {version}, not {FORMAT_VERSION}"
            )));
        }
        let (offset, len, checksum) = match (h.u64(), h.u64(), h.u64()) {
            (Some(o), Some(l), Some(c)) => (o, l, c),
            _ => return Err(damaged("no header")),
        };
        // The header isn't checksummed: check its numbers against the file before trusting
        // them with an allocation.
        let size = file.metadata().map_err(io)?.len();
        if offset.checked_add(len).is_none_or(|end| end > size) || offset < HEADER {
            return Err(damaged("table of contents out of the file"));
        }
        let len = usize::try_from(len).map_err(|_| damaged("table of contents too large"))?;
        let mut toc = vec![0u8; len];
        read_at(&file, &mut toc, offset).map_err(|_| damaged("table of contents cut short"))?;
        if XxHash3_64::oneshot(&toc) != checksum {
            return Err(damaged("table of contents checksum"));
        }
        let entries: BTreeMap<AssetId, std::sync::Arc<Entry>> = parse_toc(&toc)
            .ok_or_else(|| damaged("table of contents malformed"))?
            .into_iter()
            .map(|(id, e)| (id, std::sync::Arc::new(e)))
            .collect();
        let files = entries
            .values()
            .filter(|e| e.file_level)
            .flat_map(|e| e.sub_assets.iter().map(move |s| (*s, e.id)))
            .collect();
        Ok(Self {
            path: path.to_path_buf(),
            file,
            entries,
            files,
            bytes_read: AtomicU64::new(HEADER + len as u64),
        })
    }

    /// The package's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The entry of an asset.
    pub fn entry(&self, id: AssetId) -> Option<&Entry> {
        self.entries.get(&id).map(|e| &**e)
    }

    /// Every entry, by ID.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values().map(|e| &**e)
    }

    /// The file-level asset whose sub-asset `id` is, as this package lists it.
    pub fn file_of(&self, id: AssetId) -> Option<AssetId> {
        self.files.get(&id).copied()
    }

    /// Bytes read from the file so far: the I/O counter.
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read.load(Ordering::Relaxed)
    }

    /// Reads one block of an asset, checks its checksum, and decompresses it. Runs on a
    /// worker; corrupt data is reported naming the asset (ENG-ASSET-023).
    pub fn read_block(&self, entry: &Entry, block: &Block) -> Result<Vec<u8>, PackageError> {
        let mut stored = vec![0u8; block.stored as usize];
        read_at(&self.file, &mut stored, block.offset).map_err(|source| PackageError::Io {
            package: self.path.clone(),
            source,
        })?;
        self.bytes_read
            .fetch_add(u64::from(block.stored), Ordering::Relaxed);
        let corrupt = || PackageError::Corrupt {
            asset: entry.name.clone(),
            package: self.path.clone(),
        };
        if XxHash3_64::oneshot(&stored) != block.checksum {
            return Err(corrupt());
        }
        let mut raw = Vec::with_capacity(block.raw as usize);
        ruzstd::decoding::StreamingDecoder::new(stored.as_slice())
            .map_err(|_| corrupt())?
            .read_to_end(&mut raw)
            .map_err(|_| corrupt())?;
        if raw.len() != block.raw as usize {
            return Err(corrupt());
        }
        Ok(raw)
    }

    /// Reads a whole part, block by block: a convenience for tests and tools.
    pub fn read_part(&self, entry: &Entry, part: usize) -> Result<Vec<u8>, PackageError> {
        let mut out = Vec::new();
        if let Some(p) = entry.parts.get(part) {
            for b in &p.blocks {
                out.extend(self.read_block(entry, b)?);
            }
        }
        Ok(out)
    }
}

fn parse_toc(bytes: &[u8]) -> Option<BTreeMap<AssetId, Entry>> {
    let mut r = In { bytes };
    let count = r.u32()?;
    let mut entries = BTreeMap::new();
    for _ in 0..count {
        let id = AssetId(r.u64()?);
        let name = r.str()?;
        let kind = KindId(r.u32()?);
        let file_level = r.u32()? != 0;
        let dependencies = r.ids()?;
        let sub_assets = r.ids()?;
        let part_count = r.u32()?;
        let mut parts = Vec::new();
        for _ in 0..part_count {
            let size = r.u64()?;
            let block_count = r.u32()?;
            let mut blocks = Vec::new();
            for _ in 0..block_count {
                blocks.push(Block {
                    offset: r.u64()?,
                    stored: r.u32()?,
                    raw: r.u32()?,
                    checksum: r.u64()?,
                });
            }
            parts.push(Part { size, blocks });
        }
        entries.insert(
            id,
            Entry {
                id,
                name,
                kind,
                parts,
                dependencies,
                sub_assets,
                file_level,
            },
        );
    }
    r.bytes.is_empty().then_some(entries)
}

/// A mod asset that replaces an asset of another kind (ENG-ASSET, Packages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindMismatch {
    /// The replacing asset and its package.
    pub replacing: (String, PathBuf),
    /// The replaced asset and its package.
    pub replaced: (String, PathBuf),
}

impl fmt::Display for KindMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` in {} replaces `{}` in {}, an asset of another kind; it is left out",
            self.replacing.0,
            self.replacing.1.display(),
            self.replaced.0,
            self.replaced.1.display()
        )
    }
}

/// The package stack: shipped packages first, then cooked mods in load order. Pushing a
/// package merges its table of contents into one lookup table, so finding an asset costs one
/// hash lookup however many packages are stacked (ENG-MOD-032).
#[derive(Debug, Default)]
pub struct PackageStack {
    packages: Vec<Package>,
    /// Where each asset loads from: its package's place in the stack and its entry.
    table: IdMap<(usize, Arc<Entry>)>,
    /// The sub-assets in the table, by the file-level asset their package holds them under.
    subs: IdMap<Vec<AssetId>>,
    /// How many lookups the table has served, for tests.
    lookups: AtomicU64,
}

impl PackageStack {
    /// An empty stack.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts a package on top. Assets that replace an earlier asset of another kind are left
    /// out of it and reported. A file the package holds hides the replaced file's sub-assets
    /// that the package doesn't hold.
    pub fn push(&mut self, package: Package) -> Vec<KindMismatch> {
        let index = self.packages.len();
        let mut excluded = BTreeSet::new();
        let mut reports = Vec::new();
        for e in package.entries() {
            if let Some((at, earlier)) = self.table.get(&e.id)
                && earlier.kind != e.kind
            {
                excluded.insert(e.id);
                reports.push(KindMismatch {
                    replacing: (e.name.clone(), package.path().to_path_buf()),
                    replaced: (
                        earlier.name.clone(),
                        self.packages[*at].path().to_path_buf(),
                    ),
                });
            }
        }
        for e in package.entries() {
            if e.file_level && !excluded.contains(&e.id) {
                for sub in self.subs.remove(&e.id).unwrap_or_default() {
                    // Only where the sub-asset still loads from a package that holds it under
                    // this file.
                    let under_file = self
                        .table
                        .get(&sub)
                        .is_some_and(|(at, _)| self.packages[*at].file_of(sub) == Some(e.id));
                    if under_file {
                        self.table.remove(&sub);
                    }
                }
            }
        }
        for (id, entry) in &package.entries {
            if excluded.contains(id) {
                continue;
            }
            self.table.insert(*id, (index, entry.clone()));
            if let Some(file) = package.file_of(*id) {
                self.subs.entry(file).or_default().push(*id);
            }
        }
        self.packages.push(package);
        reports
    }

    /// The package at a place in the stack.
    pub fn package(&self, index: usize) -> Option<&Package> {
        self.packages.get(index)
    }

    /// Where an asset loads from, as the package's place in the stack and its entry.
    pub fn locate(&self, id: AssetId) -> Option<(usize, Arc<Entry>)> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.table.get(&id).cloned()
    }

    /// Where an asset loads from: the latest package that holds it, unless a later package
    /// holds its source file and so hides it.
    pub fn find(&self, id: AssetId) -> Option<(&Entry, &Package)> {
        let (index, entry) = self.locate(id)?;
        let package = self.packages.get(index)?;
        Some((package.entry(entry.id)?, package))
    }

    /// How many table lookups the stack has served (ENG-MOD-032's debug counter).
    pub fn lookups(&self) -> u64 {
        self.lookups.load(Ordering::Relaxed)
    }
}

/// Two mods that provide one logical path (ENG-MOD, Patches and conflicts); the later mod's
/// asset is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetConflict {
    /// The logical path.
    pub path: String,
    /// The earlier mod's ID.
    pub earlier: String,
    /// The later mod's ID, whose asset is used.
    pub later: String,
}

impl fmt::Display for AssetConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` and `{}` both provide the asset `{}`; `{}`'s is used",
            self.earlier, self.later, self.path, self.later
        )
    }
}

/// The asset conflicts between mods' packages, given in load order with their mod IDs, each
/// logged as a warning. A file each conflicts with the most recent earlier mod that provides
/// it, so N mods providing one path give N − 1 conflicts.
pub fn asset_conflicts(mods: &[(&str, &Package)]) -> Vec<AssetConflict> {
    let mut latest: BTreeMap<AssetId, &str> = BTreeMap::new();
    let mut conflicts = Vec::new();
    for (mod_id, package) in mods {
        for e in package.entries().filter(|e| e.file_level) {
            if let Some(earlier) = latest.insert(e.id, mod_id) {
                let conflict = AssetConflict {
                    path: e.name.clone(),
                    earlier: earlier.to_owned(),
                    later: (*mod_id).to_owned(),
                };
                log::warn!("mod conflict: {conflict}");
                conflicts.push(conflict);
            }
        }
    }
    conflicts
}

#[cfg(test)]
mod tests;

/// A package a game ships, by file name in the install directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShippedPackage {
    /// The file name.
    pub name: String,
    /// Whether the game can't run without it; voice packages, for example, are optional.
    pub required: bool,
}

/// A required shipped package that is missing or damaged: a fatal environment error
/// naming the package (ENG-ASSET-050, ENG-LOOP-048).
#[derive(Debug)]
pub struct RequiredPackageError(pub PackageError);

impl fmt::Display for RequiredPackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a required game file is missing or damaged: {}", self.0)
    }
}

impl std::error::Error for RequiredPackageError {}

impl Classify for RequiredPackageError {
    fn severity(&self) -> Severity {
        Severity::Fatal
    }
}

/// Opens the shipped packages in order, from the install directory, onto a new stack. A
/// missing optional package is skipped without a report; a damaged one is skipped with one
/// error naming it.
pub fn open_shipped(
    install: &Path,
    packages: &[ShippedPackage],
) -> Result<(PackageStack, Vec<KindMismatch>), RequiredPackageError> {
    let mut stack = PackageStack::new();
    let mut mismatches = Vec::new();
    for p in packages {
        let path = install.join(&p.name);
        match Package::open(&path) {
            Ok(package) => mismatches.extend(stack.push(package)),
            Err(e) if p.required => return Err(RequiredPackageError(e)),
            Err(PackageError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log::error!("skipping the optional package: {e}"),
        }
    }
    Ok((stack, mismatches))
}
