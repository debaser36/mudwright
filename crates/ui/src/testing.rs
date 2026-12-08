//! Test helpers: a frame runner, captured errors, and generated test fonts.

use std::cell::RefCell;
use std::sync::Once;

use log::{Level, Log, Metadata, Record};

use crate::{Screen, Ui, Viewport};

/// Runs one frame of step 4 at 1920×1080 with one screen.
pub(crate) fn frame(ui: &mut Ui, screen: &str, body: impl FnOnce(&mut Screen<'_>)) {
    ui.begin_frame(Viewport::new(1920, 1080));
    ui.declare(screen, body);
    ui.end_frame();
}

thread_local! {
    static LOGGED: RefCell<Vec<(Level, String)>> = const { RefCell::new(Vec::new()) };
}

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if record.level() <= Level::Warn {
            LOGGED.with(|w| {
                w.borrow_mut()
                    .push((record.level(), record.args().to_string()));
            });
        }
    }

    fn flush(&self) {}
}

/// Captures warnings and errors logged on the calling thread from now on.
pub(crate) fn capture_log() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    LOGGED.with(|w| w.borrow_mut().clear());
}

/// Warnings and errors logged on this thread since the last call, with their levels.
pub(crate) fn take_logged() -> Vec<(Level, String)> {
    LOGGED.with(|w| std::mem::take(&mut *w.borrow_mut()))
}

/// Advance of every glyph of a test font, in units of 1,000 per em.
pub(crate) const TEST_ADVANCE: u16 = 400;

/// A TrueType font that maps the space to an empty glyph and each of `chars` to a filled
/// rectangle 320 units wide and 300 to 700 units tall, by position. Glyph 0, the missing
/// glyph, is empty. Units are 1,000 per em; every advance is [`TEST_ADVANCE`].
pub(crate) fn test_font(chars: &[char]) -> Vec<u8> {
    fn be(out: &mut Vec<u8>, words: &[u32], bytes: usize) {
        for w in words {
            out.extend_from_slice(&w.to_be_bytes()[4 - bytes..]);
        }
    }
    let glyphs = chars.len() + 2;
    let mut map: Vec<(u32, u32)> = vec![(0x20, 1)];
    map.extend(
        chars
            .iter()
            .enumerate()
            .map(|(i, &c)| (c as u32, i as u32 + 2)),
    );
    map.sort_unstable();
    map.dedup_by_key(|m| m.0);
    let mut groups: Vec<[u32; 3]> = Vec::new();
    for (c, g) in map {
        match groups.last_mut() {
            Some(last) if last[1] + 1 == c && last[2] + (c - last[0]) == g => last[1] = c,
            _ => groups.push([c, c, g]),
        }
    }
    let mut cmap = Vec::new();
    be(&mut cmap, &[0, 1, 3, 10], 2);
    be(&mut cmap, &[12], 4);
    be(&mut cmap, &[12, 0], 2);
    be(
        &mut cmap,
        &[16 + 12 * groups.len() as u32, 0, groups.len() as u32],
        4,
    );
    for g in &groups {
        be(&mut cmap, g, 4);
    }
    let (mut glyf, mut loca, mut hmtx) = (Vec::new(), Vec::new(), Vec::new());
    for g in 0..glyphs {
        be(&mut loca, &[glyf.len() as u32], 4);
        be(&mut hmtx, &[TEST_ADVANCE.into()], 2);
        if g < 2 {
            be(&mut hmtx, &[0], 2);
            continue;
        }
        let (x0, x1, y1) = (40u32, 360u32, 300 + (g as u32 % 5) * 100);
        be(&mut hmtx, &[x0], 2);
        // One contour of four on-curve points, clockwise, with 16-bit coordinate deltas.
        be(&mut glyf, &[1, x0, 0, x1, y1, 3, 0], 2);
        glyf.extend_from_slice(&[1; 4]);
        let neg = |v: u32| v.wrapping_neg() & 0xFFFF;
        be(&mut glyf, &[x0, 0, x1 - x0, 0, 0, y1, 0, neg(y1)], 2);
        glyf.extend_from_slice(&[0, 0]);
    }
    be(&mut loca, &[glyf.len() as u32], 4);
    let n = glyphs as u32;
    let mut head = Vec::new();
    be(&mut head, &[0x0001_0000, 0x0001_0000, 0, 0x5F0F_3CF5], 4);
    be(&mut head, &[0, 1000], 2);
    head.extend_from_slice(&[0; 16]);
    be(&mut head, &[0, 0, 400, 700, 0, 8, 2, 1, 0], 2);
    let mut hhea = Vec::new();
    be(&mut hhea, &[0x0001_0000], 4);
    be(
        &mut hhea,
        &[800, 0xFFFF - 199, 0, TEST_ADVANCE.into(), 0, 0, 360, 1],
        2,
    );
    be(&mut hhea, &[0; 7], 2);
    be(&mut hhea, &[n], 2);
    let mut maxp = Vec::new();
    be(&mut maxp, &[0x0001_0000], 4);
    be(&mut maxp, &[n, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0], 2);
    // fontique registers only fonts with a name table: one family name, in English.
    let family: Vec<u32> = "Test".encode_utf16().map(u32::from).collect();
    let mut name = Vec::new();
    be(
        &mut name,
        &[0, 1, 18, 3, 1, 0x409, 1, 2 * family.len() as u32, 0],
        2,
    );
    be(&mut name, &family, 2);
    let tables: [(&[u8; 4], Vec<u8>); 8] = [
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
    ];
    let mut font = Vec::new();
    be(&mut font, &[0x0001_0000], 4);
    be(&mut font, &[8, 128, 3, 0], 2);
    let mut offset = 12 + 16 * tables.len() as u32;
    for (tag, data) in &tables {
        font.extend_from_slice(*tag);
        be(&mut font, &[0, offset, data.len() as u32], 4);
        offset += (data.len() as u32).next_multiple_of(4);
    }
    for (_, mut data) in tables {
        data.resize(data.len().next_multiple_of(4), 0);
        font.extend_from_slice(&data);
    }
    font
}
