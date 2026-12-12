//! Text through the toolkit's frame: rasterizing at the final size, line breaking, font
//! fallback, the glyph atlas, and the layout cache.

use std::collections::{BTreeMap, HashSet};

use log::Level;
use mudwright_core::math::Vec2;

use crate::atlas::GlyphKey;
use crate::raster::rasterize;
use crate::testing::{capture_log, frame, take_logged, test_font};
use crate::{
    Decl, DrawTexture, GLYPH_PAGE_LIMIT, GLYPH_PAGE_SIZE, Length, Quad, TextStyle, Ui, Viewport,
};

fn glyph_quads(ui: &Ui) -> Vec<Quad> {
    ui.draw_list()
        .quads
        .iter()
        .filter(|q| matches!(q.texture, DrawTexture::GlyphPage(_)))
        .copied()
        .collect()
}

/// The width, height, and coverage a glyph quad shows, read from its atlas page.
fn texels(ui: &Ui, q: &Quad) -> (u32, u32, Vec<u8>) {
    let DrawTexture::GlyphPage(p) = q.texture else {
        panic!("not a glyph quad: {q:?}");
    };
    let page = ui.glyph_pages().nth(p as usize).unwrap();
    let s = GLYPH_PAGE_SIZE as f32;
    let at = |v: f32| (v * s).round() as u32;
    let (x0, y0, w, h) = (
        at(q.uv.min.x),
        at(q.uv.min.y),
        at(q.uv.size().x),
        at(q.uv.size().y),
    );
    let mut out = Vec::new();
    for y in y0..y0 + h {
        let row = (y * GLYPH_PAGE_SIZE + x0) as usize;
        out.extend_from_slice(&page[row..row + w as usize]);
    }
    (w, h, out)
}

/// `n` private-use characters, which have no line break opportunities between them.
fn private_use(n: u32) -> Vec<char> {
    (0..n)
        .map(|i| char::from_u32(0xF0000 + i).unwrap())
        .collect()
}

// req: ENG-UI-016
#[test]
fn glyphs_are_rasterized_at_their_final_size_in_physical_pixels() {
    let bytes = test_font(&['A']);
    let font = skrifa::FontRef::new(&bytes).unwrap();
    // The test font's `A` (glyph 2) spans 40 to 360 units across and 0 to 500 up, of 1,000
    // per em: at 24 px, 0.96 to 8.64 px by 12 px, which skrifa rounds to 1/64 px.
    let at_24 = rasterize(&font, 2, 24.0).unwrap();
    assert_eq!((at_24.width, at_24.height), (9, 12));
    let row = &at_24.coverage[5 * 9..6 * 9];
    assert_eq!(row, &[12, 255, 255, 255, 255, 255, 255, 255, 163]);
    for (height, px) in [(1080, 24.0), (2160, 48.0)] {
        let mut ui = Ui::new();
        let f = ui.add_font(bytes.clone()).unwrap();
        let style = TextStyle::new(vec![f], 24.0);
        ui.begin_frame(Viewport::new(height * 16 / 9, height));
        ui.declare("label", |s| {
            s.label_in(Decl::new(), "A", &style);
        });
        ui.end_frame();
        let quads = glyph_quads(&ui);
        assert_eq!(quads.len(), 1);
        let expected = rasterize(&font, 2, px).unwrap();
        let (w, h, coverage) = texels(&ui, &quads[0]);
        assert_eq!((w, h), (expected.width, expected.height), "at {px} px");
        assert_eq!(coverage, expected.coverage, "at {px} px");
        let drawn = quads[0].rect.size();
        assert_eq!(drawn, Vec2::new(w as f32, h as f32), "one texel per pixel");
    }
}

// req: ENG-UI-017
#[test]
fn line_breaks_follow_the_unicode_test_file_for_latin_cyrillic_and_greek() {
    use icu_properties::props::Script;
    use parley_engine::{Analysis, AnalysisDataSources, AnalysisOptions, Analyzer};

    // parley 0.14 breaks lines with ICU4X 2.4's default segmenter, which follows Unicode 15.1.
    // The toolkit's layout takes its break opportunities from this analysis with the default
    // options; its one line breaking setting, overflow wrap, only adds breaks inside a word
    // wider than its line.
    let file = include_str!("../testdata/LineBreakTest-15.1.txt");
    let (mut analyzer, mut analysis) = (Analyzer::new(), Analysis::new());
    let sources = AnalysisDataSources::new(None);
    let mut checked = 0;
    for case in file.lines().filter(|l| !l.starts_with('#')) {
        let mut text = String::new();
        let mut expected = Vec::new();
        for (i, token) in case.split_ascii_whitespace().enumerate() {
            if i % 2 == 1 {
                text.push(char::from_u32(u32::from_str_radix(token, 16).unwrap()).unwrap());
            } else if token == "÷" && !text.is_empty() {
                expected.push(text.len());
            }
        }
        analyzer.analyze(&text, &AnalysisOptions::default(), &mut analysis, &sources);
        let info = analysis.char_info();
        let in_scope = info.iter().all(|c| {
            matches!(
                c.script,
                Script::Latin
                    | Script::Cyrillic
                    | Script::Greek
                    | Script::Common
                    | Script::Inherited
            )
        });
        if !in_scope {
            continue;
        }
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut found: Vec<usize> = (1..chars.len())
            .filter(|&k| {
                // parley marks soft wrap opportunities; a mandatory break follows its character.
                let (prev, next) = (chars[k - 1].1, chars[k].1);
                let mandatory = matches!(prev, '\n' | '\u{B}' | '\u{C}' | '\u{85}')
                    || matches!(prev, '\u{2028}' | '\u{2029}')
                    || (prev == '\r' && next != '\n');
                info[k].is_soft_wrap_opportunity() || mandatory
            })
            .map(|k| chars[k].0)
            .collect();
        found.push(text.len());
        assert_eq!(found, expected, "case `{case}`");
        checked += 1;
    }
    assert_eq!(
        checked, 4734,
        "Latin, Cyrillic, Greek, Common, and Inherited cases"
    );
}

// req: ENG-UI-017
#[test]
fn text_without_spaces_breaks_into_lines_within_the_label_width() {
    // Ideographs have a break opportunity between any two of them, and no spaces.
    let ideographs: Vec<char> = (0..200)
        .map(|i| char::from_u32(0x4E00 + i).unwrap())
        .collect();
    breaks_within_300_units(&ideographs);
    // A Latin word of 200 letters has no break opportunity, and breaks between characters.
    let word: Vec<char> = ('a'..='z').cycle().take(200).collect();
    breaks_within_300_units(&word);
}

/// Lays `chars` out in a label 300 UI units wide and checks it takes several lines, none
/// wider than the label.
fn breaks_within_300_units(chars: &[char]) {
    let text: String = chars.iter().collect();
    let mut ui = Ui::new();
    let f = ui.add_font(test_font(chars)).unwrap();
    let style = TextStyle::new(vec![f], 24.0);
    let mut id = None;
    frame(&mut ui, "text", |s| {
        id = Some(s.label_in(Decl::new().width(Length::Units(300.0)), &text, &style));
    });
    let label = ui.rect("text", id.unwrap()).unwrap();
    assert_eq!(ui.scale(), 1.0);
    let quads = glyph_quads(&ui);
    assert_eq!(quads.len(), 200);
    // Each glyph sits on its line's baseline; the rightmost ink of a line ends within its
    // advance.
    let mut lines: BTreeMap<i32, f32> = BTreeMap::new();
    for q in &quads {
        let right = lines.entry(q.rect.max.y as i32).or_insert(f32::MIN);
        *right = right.max(q.rect.max.x);
    }
    assert!(lines.len() > 1, "{} lines", lines.len());
    for (baseline, right) in &lines {
        let width = right - label.min.x;
        assert!(
            width <= 300.0,
            "the line at {baseline} is {width} units wide"
        );
    }
    let line_height = 24.0 * 1.2;
    let expected = lines.len() as f32 * line_height;
    assert!((label.size().y - expected).abs() < 0.01, "{label:?}");
}

// req: ENG-UI-018
#[test]
fn a_missing_character_comes_from_the_next_font_or_draws_a_box_with_one_warning() {
    capture_log();
    let latin: Vec<char> = ('A'..='Z').chain('a'..='z').collect();
    let greek: Vec<char> = ('Α'..='Ω').chain('α'..='ω').collect();
    let mut ui = Ui::new();
    let latin_font = ui.add_font(test_font(&latin)).unwrap();
    let greek_font = ui.add_font(test_font(&greek)).unwrap();
    let style = TextStyle::new(vec![latin_font, greek_font], 24.0);
    frame(&mut ui, "text", |s| {
        s.label_in(Decl::new(), "αβγ δε", &style);
    });
    assert_eq!(glyph_quads(&ui).len(), 5);
    assert_eq!(ui.draw_list().quads.len(), 5, "no placeholder box");
    let drawn: HashSet<GlyphKey> = ui
        .atlas()
        .keys()
        .filter(|k| ui.atlas().resident(k))
        .copied()
        .collect();
    let greek_glyph = |c: char| {
        let i = greek.iter().position(|&g| g == c).unwrap() as u32;
        GlyphKey::new(greek_font, i + 2, 24.0)
    };
    let expected: HashSet<GlyphKey> = "αβγδε".chars().map(greek_glyph).collect();
    assert_eq!(drawn, expected, "every glyph from the Greek font");

    for _ in 0..60 {
        frame(&mut ui, "text", |s| {
            s.label_in(Decl::new(), "αЖ", &style);
        });
        assert_eq!(glyph_quads(&ui).len(), 1);
        let boxes = ui.draw_list().quads.len() - 1;
        assert_eq!(boxes, 4, "the box's four edges");
    }
    let logged = take_logged();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].0, Level::Warn);
    assert!(logged[0].1.contains("U+0416"), "{}", logged[0].1);
}

/// Declares 5,000 private-use glyphs in two columns of 25 labels of 100.
fn five_thousand(ui: &mut Ui, rows: &[String], style: &TextStyle) {
    frame(ui, "glyphs", |s| {
        s.panel(Decl::new().row(), |s| {
            for column in rows.chunks(25) {
                s.panel(Decl::new(), |s| {
                    for row in column {
                        s.label_in(Decl::new(), row, style);
                    }
                });
            }
        });
    });
}

// req: ENG-UI-019
#[test]
fn the_atlas_holds_5000_distinct_glyphs_at_once() {
    let chars = private_use(5000);
    let mut ui = Ui::new();
    let f = ui.add_font(test_font(&chars)).unwrap();
    let style = TextStyle::new(vec![f], 24.0);
    let rows: Vec<String> = chars.chunks(100).map(|c| c.iter().collect()).collect();
    let mut first: Option<Vec<Quad>> = None;
    for _ in 0..60 {
        five_thousand(&mut ui, &rows, &style);
        let quads = glyph_quads(&ui);
        assert_eq!(quads.len(), 5000);
        match &first {
            None => first = Some(quads),
            Some(first) => assert!(&quads == first, "a glyph was evicted or moved"),
        }
    }
    let places: HashSet<_> = first
        .unwrap()
        .iter()
        .map(|q| (q.texture, q.uv.min.x.to_bits(), q.uv.min.y.to_bits()))
        .collect();
    assert_eq!(places.len(), 5000, "distinct atlas entries");
    for i in 0..5000 {
        assert!(ui.atlas().resident(&GlyphKey::new(f, i + 2, 24.0)));
    }
}

// req: ENG-UI-020
#[test]
fn the_atlas_stays_within_its_page_limit_and_evicts_the_longest_unused() {
    let chars = private_use(20_000);
    let mut ui = Ui::new();
    let f = ui.add_font(test_font(&chars)).unwrap();
    // 96 px: 20,000 glyphs need about twice the 16 pages.
    let style = TextStyle::new(vec![f], 96.0);
    let first: String = chars[..1].iter().collect();
    // 10 s at 60 frames a second, 2,000 new glyphs a second; the first glyph shows in every
    // frame.
    let start = |frame: usize| frame * 2000 / 60;
    for n in 0..600 {
        let new: String = chars[start(n)..start(n + 1)].iter().collect();
        frame(&mut ui, "stream", |s| {
            s.label_in(Decl::new(), &first, &style);
            s.label_in(Decl::new(), &new, &style);
        });
        assert!(ui.glyph_pages().len() <= GLYPH_PAGE_LIMIT, "frame {n}");
        let shown = 1 + new.chars().count();
        assert_eq!(glyph_quads(&ui).len(), shown, "frame {n}");
    }
    assert_eq!(ui.glyph_pages().len(), GLYPH_PAGE_LIMIT);
    let key = |i: usize| GlyphKey::new(f, i as u32 + 2, 96.0);
    for i in start(540)..20_000 {
        assert!(ui.atlas().resident(&key(i)), "glyph {i} of the last second");
    }
    assert!(
        !ui.atlas().resident(&key(1)),
        "the longest unused is evicted"
    );
    assert!(
        ui.atlas().resident(&key(0)),
        "the first glyph, used in every frame"
    );
}

// req: ENG-UI-021
#[test]
fn unchanged_text_isnt_shaped_again() {
    let latin: Vec<char> = (' '..='~').collect();
    let mut ui = Ui::new();
    let f = ui.add_font(test_font(&latin)).unwrap();
    let style = TextStyle::new(vec![f], 24.0);
    let settings = [
        ("Resolution", "1920 x 1080"),
        ("Window mode", "Borderless fullscreen"),
        ("Frame cap", "Off"),
        ("UI scale", "100 %"),
        ("Master volume", "80 %"),
    ];
    for n in 0..3 {
        frame(&mut ui, "settings", |s| {
            s.panel(Decl::new().width(Length::Units(800.0)), |s| {
                for (name, value) in settings {
                    s.panel(Decl::new().row().gap(20.0), |s| {
                        s.label_in(Decl::new().grow(1.0), name, &style);
                        s.button(Decl::new().size(300.0, 40.0));
                        s.label_in(Decl::new(), value, &style);
                    });
                }
            });
        });
        let shaped = ui.texts_shaped();
        if n == 0 {
            assert!(shaped >= 10, "{shaped}");
        } else {
            assert_eq!(shaped, 0, "frame {n}");
        }
    }
}
