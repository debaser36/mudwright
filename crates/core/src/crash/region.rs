//! The memory the game shares with its crash helper (ENG-DIAG, Crash reports): the ring
//! buffer's log lines and the crash report sections' latest text. The game writes it, and the
//! helper reads it when it writes a report, since a crashed process can't be asked for them.
//!
//! It is a file mapped by both processes. Each slot is a sequence lock: the writer clears the
//! slot's sequence number, writes the text, then stores the number again, and a reader keeps a
//! slot only if the number was the same, and not zero, before and after it read the text.

use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering, fence};

use memmap2::MmapRaw;

const MAGIC: u64 = u64::from_le_bytes(*b"MWCRASH1");
/// The log lines kept: the ring buffer's capacity, so a line has the slot it has there.
pub(crate) const LINES: usize = 200;
/// The crash report sections kept.
pub(crate) const SECTIONS: usize = 24;
const LINE_BYTES: usize = 512;
const NAME_BYTES: usize = 64;
const TEXT_BYTES: usize = 2048;

/// The header: the magic number, the frame signal, the count of native message boxes open,
/// the game's process and main thread IDs, and whether a panic is being reported. Padded to a
/// multiple of 16.
const HEADER: usize = 48;
const FRAMES_AT: usize = 8;
const PAUSES_AT: usize = 16;
const IDS_AT: usize = 24;
const PANIC_AT: usize = 32;
/// A slot: the sequence number, the text's length, then the text.
const SLOT_HEADER: usize = 16;
const LINE_SLOT: usize = SLOT_HEADER + LINE_BYTES;
const SECTION_SLOT: usize = SLOT_HEADER + NAME_BYTES + TEXT_BYTES;
const LINES_AT: usize = HEADER;
const SECTIONS_AT: usize = LINES_AT + LINES * LINE_SLOT;
const SIZE: usize = SECTIONS_AT + SECTIONS * SECTION_SLOT;

/// One process's mapping of the shared memory.
pub(crate) struct Region {
    map: MmapRaw,
}

impl Region {
    /// Creates the file at `path` and maps it; the game does this before it starts the helper.
    pub(crate) fn create(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        file.set_len(SIZE as u64)?;
        let region = Self {
            map: MmapRaw::map_raw(&file)?,
        };
        region.word(0).store(MAGIC, Ordering::Release);
        Ok(region)
    }

    /// Maps the file the game created; the helper does this.
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let map = MmapRaw::map_raw(&file)?;
        if map.len() < SIZE {
            return Err(io::Error::other("the shared crash memory is too small"));
        }
        let region = Self { map };
        if region.word(0).load(Ordering::Acquire) != MAGIC {
            return Err(io::Error::other(
                "the shared crash memory isn't initialized",
            ));
        }
        Ok(region)
    }

    /// The frame signal: the main thread counts a finished frame (ENG-DIAG, Crash reports).
    pub(crate) fn frame_done(&self) {
        self.word(FRAMES_AT).fetch_add(1, Ordering::Release);
    }

    /// The frames the game finished.
    pub(crate) fn frames(&self) -> u64 {
        self.word(FRAMES_AT).load(Ordering::Acquire)
    }

    /// Counts a native message box opening (`true`) or closing; the hang watch doesn't count
    /// time while one is open.
    pub(crate) fn pause(&self, open: bool) {
        if open {
            self.word(PAUSES_AT).fetch_add(1, Ordering::AcqRel);
        } else {
            self.word(PAUSES_AT).fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Whether a native message box is open.
    pub(crate) fn paused(&self) -> bool {
        self.word(PAUSES_AT).load(Ordering::Acquire) != 0
    }

    /// Says whether a panic is being reported, which gives the hang watch more patience.
    pub(crate) fn set_panicking(&self, panicking: bool) {
        self.word(PANIC_AT)
            .store(u64::from(panicking), Ordering::Release);
    }

    /// Whether a panic is being reported.
    pub(crate) fn panicking(&self) -> bool {
        self.word(PANIC_AT).load(Ordering::Acquire) != 0
    }

    /// Records the game's process ID and main thread ID, which a hang's minidump blames.
    pub(crate) fn set_ids(&self, process: u32, main_thread: u32) {
        let ids = u64::from(process) | (u64::from(main_thread) << 32);
        self.word(IDS_AT).store(ids, Ordering::Release);
    }

    /// The game's process ID and main thread ID.
    pub(crate) fn ids(&self) -> (u32, u32) {
        let ids = self.word(IDS_AT).load(Ordering::Acquire);
        (ids as u32, (ids >> 32) as u32)
    }

    /// Mirrors a ring buffer line with its sequence number.
    pub(crate) fn put_line(&self, seq: u64, line: &str) {
        let at = LINES_AT + (seq % LINES as u64) as usize * LINE_SLOT;
        self.put_slot(at, seq, &[(0, clip(line, LINE_BYTES))]);
    }

    /// The log lines, oldest first; a line cut short ends with an ellipsis.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines: Vec<(u64, String)> = (0..LINES)
            .filter_map(|i| {
                let (seq, bytes) = self.get_slot(LINES_AT + i * LINE_SLOT, LINE_BYTES)?;
                let mut line = String::from_utf8_lossy(&bytes).into_owned();
                if !line.ends_with('\n') {
                    line.push_str("…\n");
                }
                Some((seq, line))
            })
            .collect();
        lines.sort_unstable_by_key(|(seq, _)| *seq);
        lines.into_iter().map(|(_, line)| line).collect()
    }

    /// Mirrors a crash report section's latest text; sections past [`SECTIONS`] aren't kept.
    pub(crate) fn put_section(&self, index: usize, name: &str, text: &str) {
        if index >= SECTIONS {
            return;
        }
        let at = SECTIONS_AT + index * SECTION_SLOT;
        let name = clip(name, NAME_BYTES);
        let mut named = [0u8; NAME_BYTES];
        named[..name.len()].copy_from_slice(name.as_bytes());
        let seq = self.word(at).load(Ordering::Relaxed) + 1;
        self.put_slot(
            at,
            seq,
            &[
                (0, std::str::from_utf8(&named).unwrap_or_default()),
                (NAME_BYTES, clip(text, TEXT_BYTES)),
            ],
        );
    }

    /// The sections with their latest text, in registration order.
    pub(crate) fn sections(&self) -> Vec<(String, String)> {
        (0..SECTIONS)
            .filter_map(|i| {
                let (_, bytes) =
                    self.get_slot(SECTIONS_AT + i * SECTION_SLOT, NAME_BYTES + TEXT_BYTES)?;
                let (name, text) = bytes.split_at(NAME_BYTES.min(bytes.len()));
                let name = String::from_utf8_lossy(name)
                    .trim_end_matches('\0')
                    .to_owned();
                Some((name, String::from_utf8_lossy(text).into_owned()))
            })
            .collect()
    }

    /// Writes parts of a slot's body at their offsets; the length word holds the end of the
    /// last part.
    fn put_slot(&self, at: usize, seq: u64, parts: &[(usize, &str)]) {
        let seq_word = self.word(at);
        seq_word.store(0, Ordering::Relaxed);
        fence(Ordering::Release);
        let mut end = 0;
        for (offset, text) in parts {
            self.put(at + SLOT_HEADER + offset, text.as_bytes());
            end = offset + text.len();
        }
        self.word(at + 8).store(end as u64, Ordering::Relaxed);
        seq_word.store(seq.max(1), Ordering::Release);
    }

    /// A slot's sequence number and body, or none if it is empty or was being written.
    fn get_slot(&self, at: usize, max: usize) -> Option<(u64, Vec<u8>)> {
        let seq = self.word(at).load(Ordering::Acquire);
        if seq == 0 {
            return None;
        }
        let len = (self.word(at + 8).load(Ordering::Relaxed) as usize).min(max);
        let bytes = self.get(at + SLOT_HEADER, len);
        fence(Ordering::Acquire);
        (self.word(at).load(Ordering::Relaxed) == seq).then_some((seq, bytes))
    }

    fn word(&self, at: usize) -> &AtomicU64 {
        assert!(at.is_multiple_of(8) && at + 8 <= self.map.len());
        // SAFETY: the mapping is page-aligned and at least `at + 8` bytes long, so the
        // address is aligned for a u64 and valid while `self` lives; both processes only
        // access the word atomically.
        unsafe { AtomicU64::from_ptr(self.map.as_mut_ptr().add(at).cast()) }
    }

    fn put(&self, at: usize, bytes: &[u8]) {
        assert!(at + bytes.len() <= self.map.len());
        // SAFETY: the range is inside the mapping. In the game, a slot's bytes are written
        // only under the lock of the ring buffer slot or the section that owns it, and the
        // helper reads them in another process, checking the sequence number afterwards.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.map.as_mut_ptr().add(at),
                bytes.len(),
            );
        }
    }

    fn get(&self, at: usize, len: usize) -> Vec<u8> {
        assert!(at + len <= self.map.len());
        let mut out = vec![0u8; len];
        // SAFETY: the range is inside the mapping, and `out` has `len` bytes. Torn reads of a
        // slot being written are discarded by the sequence check.
        unsafe {
            std::ptr::copy_nonoverlapping(self.map.as_ptr().add(at), out.as_mut_ptr(), len);
        }
        out
    }
}

/// The longest prefix of `text` that fits in `max` bytes, cut at a character boundary.
fn clip(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_mapping_reads_the_lines_and_sections_the_first_wrote() {
        let path = std::env::temp_dir().join(format!("mudwright-region-{}", std::process::id()));
        let game = Region::create(&path).unwrap();
        for seq in 1..=(LINES as u64 + 5) {
            game.put_line(seq, &format!("line {seq}\n"));
        }
        game.put_line(LINES as u64 + 6, &"é".repeat(LINE_BYTES));
        game.put_section(0, "Build version", "0.0.0");
        game.put_section(1, "Active mods", "none");
        game.put_section(0, "Build version", "1.2.3");
        game.put_section(SECTIONS, "Past the end", "dropped");

        let helper = Region::open(&path).unwrap();
        let lines = helper.lines();
        assert_eq!(lines.len(), LINES);
        assert_eq!(lines[0], "line 7\n");
        assert_eq!(lines[LINES - 2], format!("line {}\n", LINES + 5));
        assert!(lines[LINES - 1].starts_with("éé") && lines[LINES - 1].ends_with("…\n"));
        assert_eq!(
            helper.sections(),
            [
                ("Build version".to_owned(), "1.2.3".to_owned()),
                ("Active mods".to_owned(), "none".to_owned())
            ]
        );
        assert_eq!(helper.frames(), 0);
        game.frame_done();
        game.frame_done();
        game.pause(true);
        game.set_ids(41, 42);
        assert_eq!(helper.frames(), 2);
        assert!(helper.paused());
        assert_eq!(helper.ids(), (41, 42));
        game.pause(false);
        assert!(!helper.paused());
        assert!(!helper.panicking());
        game.set_panicking(true);
        assert!(helper.panicking());
        drop((game, helper));
        std::fs::remove_file(&path).unwrap();
    }
}
