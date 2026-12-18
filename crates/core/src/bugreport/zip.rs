//! A streaming writer of plain zip archives: deflated entries, no zip64 records. A bundle stays
//! far below the 4 GiB that a zip without them can hold; an entry or archive past it is an error,
//! never a damaged archive.

use std::io::{self, Write};

const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const END_SIG: u32 = 0x0605_4b50;
const DEFLATED: u16 = 8;
/// Version 2.0: deflate.
const VERSION: u16 = 20;
/// Made on Unix, so tools read the external attributes as a mode.
const MADE_BY: u16 = 3 << 8 | VERSION;
/// A regular file, readable by everyone.
const EXTERNAL: u32 = 0o100_644 << 16;
/// The names are UTF-8.
const UTF8_NAMES: u16 = 0x0800;

/// The deflate level: a fair balance for text, which most of a bundle is.
const LEVEL: u8 = 6;

/// A zip archive written entry by entry into `out`.
pub(crate) struct ZipWriter<W: Write> {
    out: W,
    written: u64,
    central: Vec<u8>,
    count: u16,
    /// The archive's time in MS-DOS form: time, then date.
    dos_time: [u16; 2],
}

fn too_big() -> io::Error {
    io::Error::other("the bug report is larger than 4 GiB")
}

fn small(value: u64) -> io::Result<u32> {
    u32::try_from(value).map_err(|_| too_big())
}

impl<W: Write> ZipWriter<W> {
    /// A writer whose entries carry the UTC time `(year, month, day, hour, minute, second)`.
    pub(crate) fn new(out: W, time: (u32, u32, u32, u32, u32, u32)) -> Self {
        let (year, month, day, hour, minute, second) = time;
        let date = (year.saturating_sub(1980).min(127) << 9) | (month << 5) | day;
        let time = (hour << 11) | (minute << 5) | (second / 2);
        Self {
            out,
            written: 0,
            central: Vec::new(),
            count: 0,
            dos_time: [time as u16, date as u16],
        }
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    /// Adds an entry named `name` that holds `data`, deflated.
    pub(crate) fn add(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let packed = miniz_oxide::deflate::compress_to_vec(data, LEVEL);
        let crc = crc32fast::hash(data);
        let size = small(data.len() as u64)?;
        let compressed = small(packed.len() as u64)?;
        let offset = small(self.written)?;
        let name_len = u16::try_from(name.len()).map_err(|_| io::Error::other("name too long"))?;
        self.count = self
            .count
            .checked_add(1)
            .ok_or_else(|| io::Error::other("too many entries"))?;
        let [time, date] = self.dos_time;
        // The fields that the local and the central header share, from the flags on.
        let mut shared = Vec::with_capacity(26);
        for half in [UTF8_NAMES, DEFLATED, time, date] {
            shared.extend_from_slice(&half.to_le_bytes());
        }
        for word in [crc, compressed, size] {
            shared.extend_from_slice(&word.to_le_bytes());
        }
        shared.extend_from_slice(&name_len.to_le_bytes());
        shared.extend_from_slice(&0u16.to_le_bytes()); // extra field length

        let mut local = Vec::with_capacity(30 + name.len());
        local.extend_from_slice(&LOCAL_SIG.to_le_bytes());
        local.extend_from_slice(&VERSION.to_le_bytes());
        local.extend_from_slice(&shared);
        local.extend_from_slice(name.as_bytes());
        self.put(&local)?;
        self.put(&packed)?;

        let c = &mut self.central;
        c.extend_from_slice(&CENTRAL_SIG.to_le_bytes());
        c.extend_from_slice(&MADE_BY.to_le_bytes());
        c.extend_from_slice(&VERSION.to_le_bytes());
        c.extend_from_slice(&shared);
        c.extend_from_slice(&[0; 6]); // comment length, disk number, internal attributes
        c.extend_from_slice(&EXTERNAL.to_le_bytes());
        c.extend_from_slice(&offset.to_le_bytes());
        c.extend_from_slice(name.as_bytes());
        Ok(())
    }

    /// Writes the central directory and returns the output, flushed.
    pub(crate) fn finish(mut self) -> io::Result<W> {
        let offset = small(self.written)?;
        let size = small(self.central.len() as u64)?;
        let central = std::mem::take(&mut self.central);
        self.put(&central)?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&END_SIG.to_le_bytes());
        end.extend_from_slice(&[0; 4]); // this disk, the directory's disk
        end.extend_from_slice(&self.count.to_le_bytes());
        end.extend_from_slice(&self.count.to_le_bytes());
        end.extend_from_slice(&size.to_le_bytes());
        end.extend_from_slice(&offset.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes()); // comment length
        self.put(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("not a bundle: {what}"))
}

fn le16(b: &[u8], at: usize) -> io::Result<usize> {
    b.get(at..at + 2)
        .map(|s| usize::from(u16::from_le_bytes([s[0], s[1]])))
        .ok_or_else(|| bad("truncated"))
}

fn le32(b: &[u8], at: usize) -> io::Result<usize> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
        .ok_or_else(|| bad("truncated"))
}

/// The entries of an archive that [`ZipWriter`] wrote, uncompressed, in order.
pub(crate) fn read(bytes: &[u8]) -> io::Result<Vec<(String, Vec<u8>)>> {
    let end = bytes
        .len()
        .checked_sub(22)
        .filter(|&at| le32(bytes, at).ok() == Some(END_SIG as usize))
        .ok_or_else(|| bad("no end record"))?;
    let count = le16(bytes, end + 10)?;
    let mut at = le32(bytes, end + 16)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if le32(bytes, at)? != CENTRAL_SIG as usize {
            return Err(bad("central header"));
        }
        let crc = le32(bytes, at + 16)?;
        let compressed = le32(bytes, at + 20)?;
        let name_len = le16(bytes, at + 28)?;
        let skip = le16(bytes, at + 30)? + le16(bytes, at + 32)?;
        let offset = le32(bytes, at + 42)?;
        let name = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| bad("name"))?;
        let name = String::from_utf8(name.to_vec()).map_err(|_| bad("name"))?;
        at += 46 + name_len + skip;
        let data_at = offset + 30 + le16(bytes, offset + 26)? + le16(bytes, offset + 28)?;
        let packed = bytes
            .get(data_at..data_at + compressed)
            .ok_or_else(|| bad("data"))?;
        let data = miniz_oxide::inflate::decompress_to_vec(packed).map_err(|_| bad("deflate"))?;
        if crc32fast::hash(&data) as usize != crc {
            return Err(bad("checksum"));
        }
        entries.push((name, data));
    }
    Ok(entries)
}
