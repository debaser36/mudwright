//! Tests of the terrain source, its cook, and the cooked terrain.

use crate::cooked::Terrain;
use crate::source::TerrainError;
use crate::testkit::{FILE, Files, gray8, gray16, layer, rgba8, source};

fn named(errors: &[TerrainError]) -> bool {
    !errors.is_empty() && errors.iter().all(|e| e.source == FILE)
}

/// Weight images for `points` × `points` weight points, painted with `weights(x, z)`: the
/// weight of each of the `images` × 4 layers.
fn weight_pngs(points: u32, images: usize, weights: impl Fn(u32, u32) -> Vec<u8>) -> Vec<Vec<u8>> {
    (0..images)
        .map(|i| {
            rgba8(points, points, |x, z| {
                let w = weights(x, z);
                std::array::from_fn(|k| w.get(4 * i + k).copied().unwrap_or(0))
            })
        })
        .collect()
}

fn with_weights(files: &mut Files, images: Vec<Vec<u8>>) -> String {
    let names: Vec<String> = (0..images.len()).map(|i| format!("\"t/w{i}\"")).collect();
    for (i, png) in images.into_iter().enumerate() {
        files.png(&format!("t/w{i}"), png);
    }
    format!("weight_images = [{}]", names.join(", "))
}

/// One layer painted fully at each weight point, chosen by `layer_of`.
fn painted(layer_of: impl Fn(u32, u32) -> usize) -> Terrain {
    let mut files = Files::flat(33);
    let images = weight_pngs(17, 4, |x, z| {
        let mut w = vec![0; 16];
        w[layer_of(x, z)] = 255;
        w
    });
    let top = with_weights(&mut files, images);
    files.cook(&source(&top, 16)).unwrap().terrain
}

// req: ENG-TER-001
#[test]
fn heights_land_on_their_grid_positions() {
    let n = 65u32;
    let mut seed = 12345u32;
    let mut picks: Vec<(u32, u32, u16)> = Vec::new();
    while picks.len() < 20 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let (c, r, v) = ((seed >> 8) % n, (seed >> 18) % n, (seed >> 16) as u16);
        let special = c == r || c + r == n - 1;
        if !special && !picks.iter().any(|p| (p.0, p.1) == (c, r)) {
            picks.push((c, r, v));
        }
    }
    let mut files = Files::default();
    let image = gray16(n, n, |c, r| {
        picks
            .iter()
            .find(|p| (p.0, p.1) == (c, r))
            .map_or(0, |p| p.2)
    });
    files.png("t/height", image);
    let terrain = files.cook(&source("", 1)).unwrap().terrain;
    let half_step = 400.0 / 65535.0 / 2.0;
    for (c, r, v) in picks {
        let expected = -20.0 + f64::from(v) / 65535.0 * 400.0;
        let got = f64::from(terrain.sample_height(c, r).unwrap());
        assert!(
            (got - expected).abs() <= half_step,
            "({c}, {r}): {got} vs {expected}"
        );
        // Columns run along +X and rows along +Z from the grid's origin, centered here.
        assert_eq!(
            terrain.sample_position(c, r),
            [c as f32 - 32.0, r as f32 - 32.0]
        );
    }
    // Value 0 is the range's bottom, whatever the image's own darkest value is.
    files.png("t/height", gray16(n, n, |_, _| 32768));
    let mid = files.cook(&source("", 1)).unwrap().terrain;
    let height = f64::from(mid.sample_height(5, 7).unwrap());
    assert!((height - (-20.0 + 32768.0 / 65535.0 * 400.0)).abs() <= half_step);
    assert_eq!(terrain.sample_height(0, 1), Some(-20.0));
}

// req: ENG-TER-002
#[test]
fn spacing_is_set_per_terrain_within_its_range() {
    let files = Files::flat(33);
    for (top, spacing) in [
        ("spacing = 0.5", 0.5),
        ("spacing = 1", 1.0),
        ("spacing = 4", 4.0),
        ("", 1.0),
    ] {
        let terrain = files.cook(&source(top, 1)).unwrap().terrain;
        assert_eq!(terrain.spacing, spacing, "{top}");
        assert_eq!(terrain.origin, [-16.0 * spacing; 2], "centered, {top}");
    }
    for top in ["spacing = 0.25", "spacing = 5"] {
        let errors = files.cook(&source(top, 1)).unwrap_err();
        assert!(named(&errors), "{top}: {errors:?}");
        assert!(errors[0].problem.contains("spacing"), "{errors:?}");
    }
}

// req: ENG-TER-003
#[test]
fn grids_follow_the_side_and_bound_rules() {
    // The largest grid, centered at 1 m, and the same grid placed 100 m off center.
    let mut files = Files::flat(8001);
    let terrain = files.cook(&source("", 1)).unwrap().terrain;
    assert_eq!((terrain.width, terrain.depth), (8001, 8001));
    assert_eq!(terrain.origin, [-4000.0; 2]);
    assert_eq!(terrain.heights.len(), 8001 * 8001);
    drop(terrain);
    let errors = files
        .cook(&source("origin = [-3900, -3900]", 1))
        .unwrap_err();
    assert!(named(&errors), "{errors:?}");
    assert!(errors[0].problem.contains("bound"), "{errors:?}");
    // 8,033 samples are more than the most, and 1,000 aren't a multiple of 32 cells plus one.
    for samples in [8033, 1000] {
        files.png("t/height", gray16(samples, samples, |_, _| 0));
        let errors = files.cook(&source("", 1)).unwrap_err();
        assert!(named(&errors), "{samples}: {errors:?}");
        assert_eq!(errors[0].image.as_deref(), Some("t/height"));
    }
    // A height range reaching 4,100 m leaves the bound.
    let files = Files::flat(33);
    let top = "heightmap = \"t/height\"\nheight_range = [0, 4100]\n";
    let errors = files.cook(&format!("{top}{}", layer(0, ""))).unwrap_err();
    assert!(named(&errors), "{errors:?}");
    assert!(errors[0].problem.contains("height_range"), "{errors:?}");
}

// req: ENG-TER-005
#[test]
fn a_terrain_has_at_most_16_layers() {
    let files = Files::flat(33);
    assert_eq!(
        files.cook(&source("", 16)).unwrap().terrain.layers.len(),
        16
    );
    let errors = files.cook(&source("", 17)).unwrap_err();
    assert!(named(&errors), "{errors:?}");
    assert!(errors[0].problem.contains("layers"), "{errors:?}");
}

// req: ENG-TER-006
#[test]
fn the_four_strongest_weights_are_kept_and_renormalized() {
    let mut files = Files::flat(33);
    let images = weight_pngs(17, 2, |x, z| match (x, z) {
        // Five layers at 0.3, 0.25, 0.2, 0.15, and 0.1.
        (3, 4) => vec![77, 64, 51, 38, 26],
        // Five layers at 0.2 each: the lower indices win the tie.
        (5, 6) => vec![51; 5],
        // The strongest layer has the highest index; four others tie.
        (7, 8) => vec![100, 100, 100, 0, 0, 100, 0, 200],
        _ => vec![255],
    });
    let top = with_weights(&mut files, images);
    let t = files.cook(&source(&top, 8)).unwrap().terrain;
    let at = |x, z| t.weight_point(x, z).unwrap();
    let near = |got: [f32; 4], expected: [f32; 4]| {
        for (g, e) in got.iter().zip(expected) {
            assert!((g - e).abs() <= 2.0 / 255.0, "{got:?} vs {expected:?}");
        }
    };
    assert_eq!(at(3, 4).layers(), [0, 1, 2, 3]);
    near(at(3, 4).weights(), [0.3, 0.25, 0.2, 0.15].map(|w| w / 0.9));
    assert_eq!(at(5, 6).layers(), [0, 1, 2, 3]);
    near(at(5, 6).weights(), [0.25; 4]);
    assert_eq!(at(7, 8).layers(), [7, 0, 1, 2]);
    near(at(7, 8).weights(), [0.4, 0.2, 0.2, 0.2]);
    for p in [at(3, 4), at(5, 6), at(7, 8)] {
        assert_eq!(
            p.raw_weights().iter().map(|&w| u32::from(w)).sum::<u32>(),
            255
        );
    }
}

// req: ENG-TER-007
#[test]
fn the_weight_resolution_sets_the_weight_points_per_side() {
    let mut files = Files::flat(1025);
    for (top, points) in [
        ("weight_resolution = \"full\"", 1025),
        ("weight_resolution = \"half\"", 513),
        ("weight_resolution = \"quarter\"", 257),
        ("", 513),
    ] {
        let images = weight_pngs(points, 1, |_, _| vec![255]);
        let weights = with_weights(&mut files, images);
        let t = files
            .cook(&source(&format!("{weights}\n{top}"), 1))
            .unwrap()
            .terrain;
        assert_eq!(t.weight_points(), (points, points), "{top}");
        assert_eq!(t.weights.len(), points as usize * points as usize);
    }
    // Images of the other resolutions' sizes don't fit.
    let errors = files
        .cook(&source(
            "weight_images = [\"t/w0\"]\nweight_resolution = \"quarter\"",
            1,
        ))
        .unwrap_err();
    assert_eq!(errors[0].image.as_deref(), Some("t/w0"));
}

// req: ENG-TER-028
#[test]
fn the_cooker_rejects_each_broken_rule_naming_the_source_and_the_image() {
    let covers = |n: usize| {
        layer(
            0,
            &"[[layer.cover]]\nmesh = \"t/m\"\ndensity = 1\n".repeat(n),
        )
    };
    let flat = || Files::flat(33);
    let top =
        |extra: &str| format!("heightmap = \"t/height\"\nheight_range = [-20, 380]\n{extra}\n");
    let cases: Vec<(&str, Files, String, Option<&str>, &str)> = vec![
        (
            "an 8-bit heightmap",
            {
                let mut f = Files::default();
                f.png("t/height", gray8(33, 33, |_, _| 0));
                f
            },
            source("", 1),
            Some("t/height"),
            "16-bit",
        ),
        (
            "an inverted height range",
            flat(),
            format!(
                "heightmap = \"t/height\"\nheight_range = [380, -20]\n{}",
                layer(0, "")
            ),
            None,
            "height_range",
        ),
        (
            "a hole mask one pixel too wide",
            {
                let mut f = flat();
                f.png("t/holes", gray8(34, 33, |_, _| 0));
                f
            },
            source("hole_mask = \"t/holes\"", 1),
            Some("t/holes"),
            "34 × 33",
        ),
        (
            "a weight image one pixel too wide",
            {
                let mut f = flat();
                f.png("t/w0", rgba8(18, 17, |_, _| [0; 4]));
                f
            },
            source("weight_images = [\"t/w0\"]", 1),
            Some("t/w0"),
            "18 × 17",
        ),
        (
            "five weight images",
            {
                let mut f = flat();
                for i in 0..5 {
                    f.png(&format!("t/w{i}"), rgba8(17, 17, |_, _| [0; 4]));
                }
                f
            },
            source(
                "weight_images = [\"t/w0\", \"t/w1\", \"t/w2\", \"t/w3\", \"t/w4\"]",
                1,
            ),
            None,
            "at most 4",
        ),
        ("no layers", flat(), source("", 0), None, "0 layers"),
        (
            "a weight for a layer that doesn't exist",
            {
                let mut f = flat();
                f.png("t/w0", rgba8(17, 17, |_, _| [0; 4]));
                f.png(
                    "t/w1",
                    rgba8(17, 17, |x, z| {
                        if (x, z) == (2, 3) {
                            [0, 0, 0, 9]
                        } else {
                            [0; 4]
                        }
                    }),
                );
                f
            },
            source("weight_images = [\"t/w0\", \"t/w1\"]", 5),
            Some("t/w1"),
            "layer 7",
        ),
        (
            "five ground cover entries",
            flat(),
            format!("{}{}", top(""), covers(5)),
            None,
            "5 ground cover",
        ),
        (
            "a ground cover mesh of 300 triangles",
            {
                let mut f = flat();
                f.mesh("t/m", 300);
                f
            },
            format!("{}{}", top(""), covers(1)),
            None,
            "300 triangles",
        ),
        (
            "a far shading distance of 40 m",
            flat(),
            source("far_shading_distance = 40", 1),
            None,
            "far_shading_distance",
        ),
        (
            "a cover distance of 250 m",
            flat(),
            source("cover_distance = 250", 1),
            None,
            "cover_distance",
        ),
        (
            "a heightmap that is no asset",
            Files::default(),
            source("", 1),
            Some("t/height"),
            "no asset",
        ),
        (
            "a source that doesn't parse",
            flat(),
            "heightmap = ".to_owned(),
            None,
            "parse",
        ),
        (
            "a layer without tiling",
            flat(),
            format!(
                "{}[[layer]]\nbase_color = \"t/a\"\nnormal = \"t/b\"\norm = \"t/c\"\n",
                top("")
            ),
            None,
            "tiling",
        ),
        (
            "an unknown key",
            flat(),
            source("sky = 1", 1),
            None,
            "unknown key",
        ),
    ];
    for (what, files, text, image, problem) in cases {
        let errors = files.cook(&text).expect_err(what);
        assert!(named(&errors), "{what}: {errors:?}");
        let found = errors
            .iter()
            .any(|e| e.image.as_deref() == image && e.problem.contains(problem));
        assert!(found, "{what}: {errors:?}");
    }
}

// req: ENG-TER-029
#[test]
fn channel_k_of_image_i_holds_layer_4i_plus_k() {
    let mut files = Files::flat(33);
    let mut images = weight_pngs(17, 2, |_, _| vec![0; 8]);
    images[1] = rgba8(17, 17, |_, _| [0, 0, 255, 0]);
    let top = with_weights(&mut files, images);
    let t = files.cook(&source(&top, 8)).unwrap().terrain;
    for (x, z) in [(-16.0, -16.0), (0.0, 0.0), (15.9, -3.0), (16.0, 16.0)] {
        assert_eq!(t.strongest_layer_at(x, z), Some(6), "({x}, {z})");
    }
    assert_eq!(t.weight_point(4, 4).unwrap().layers()[0], 6);
}

// req: ENG-TER-030
#[test]
fn without_weights_a_point_is_layer_0_alone() {
    let mut files = Files::flat(33);
    let plain = files.cook(&source("", 3)).unwrap().terrain;
    let images = weight_pngs(17, 1, |_, _| vec![0; 4]);
    let top = with_weights(&mut files, images);
    let zeros = files.cook(&source(&top, 3)).unwrap().terrain;
    let images = weight_pngs(17, 1, |_, _| vec![255, 0, 0, 0]);
    let top = with_weights(&mut files, images);
    let full = files.cook(&source(&top, 3)).unwrap().terrain;
    for t in [&plain, &zeros, &full] {
        for (x, z) in [(-16.0, -16.0), (0.5, 3.5), (16.0, 16.0)] {
            assert_eq!(t.strongest_layer_at(x, z), Some(0));
        }
        let p = t.weight_point(5, 9).unwrap();
        assert_eq!((p.layers()[0], p.raw_weights()), (0, [255, 0, 0, 0]));
    }
    // The painted patches cook to the same weights, so they shade alike.
    assert_eq!(zeros.weights, full.weights);
}

// req: ENG-TER-017
#[test]
fn a_hit_names_the_strongest_layer_at_the_nearest_weight_point() {
    // Patches of layers 0, 7, and 15; weight points are 2 m apart from x = -16.
    let t = painted(|x, _| match x {
        0..6 => 0,
        6..12 => 7,
        _ => 15,
    });
    for (px, layer) in [(2, 0), (8, 7), (14, 15)] {
        let x = -16.0 + 2.0 * px as f32;
        assert_eq!(t.strongest_layer_at(x, 1.0), Some(layer), "x = {x}");
    }
    // A sharp border between layers 2 and 5, at the weight points 7 and 8: their midpoint is
    // x = -1, and a tenth of a cell either side belongs to the nearer point.
    let t = painted(|x, _| if x <= 7 { 2 } else { 5 });
    assert_eq!(t.strongest_layer_at(-1.1, 0.0), Some(2));
    assert_eq!(t.strongest_layer_at(-0.9, 0.0), Some(5));
    assert_eq!(t.strongest_layer_at(40.0, 0.0), None);
}

#[test]
fn hole_cells_follow_the_masks_pixels_but_not_its_last_row_and_column() {
    let mut files = Files::flat(33);
    let inside = |c: u32, r: u32| (10..14).contains(&c) && (6..10).contains(&r);
    files.png(
        "t/holes",
        gray8(33, 33, |c, r| {
            u8::from(inside(c, r) || c == 32 && r == 3 || r == 32 && c == 3) * 7
        }),
    );
    let t = files
        .cook(&source("hole_mask = \"t/holes\"", 1))
        .unwrap()
        .terrain;
    for cz in 0..32 {
        for cx in 0..32 {
            assert_eq!(t.is_hole(cx, cz), inside(cx, cz), "cell ({cx}, {cz})");
        }
    }
    assert!(!t.is_hole(32, 3) && !t.is_hole(3, 32));
    let plain = Files::flat(33).cook(&source("", 1)).unwrap().terrain;
    assert!(plain.holes.is_empty() && !plain.is_hole(10, 6));
}

#[test]
fn the_cooked_bytes_round_trip_and_bad_bytes_fail_without_panicking() {
    let mut files = Files::flat(65);
    files.png("t/holes", gray8(65, 65, |c, r| u8::from(c == r)));
    let images = weight_pngs(33, 1, |x, z| vec![(x * 7) as u8, (z * 5) as u8, 9, 0]);
    let weights = with_weights(&mut files, images);
    let cover = "[[layer.cover]]\nmesh = \"t/grass\"\ndensity = 12.5\nsize = [0.8, 1.2]\nmin_weight = 0.4\n";
    let text = format!(
        "{}{}{}",
        source(&format!("{weights}\nhole_mask = \"t/holes\""), 2),
        layer(2, &format!("surface = \"rock\"\n{cover}")),
        ""
    );
    let cooked = files.cook(&text).unwrap();
    assert_eq!(cooked.references.len(), 10, "{:?}", cooked.references);
    assert_eq!(cooked.images, ["t/height.png", "t/holes.png", "t/w0.png"]);
    let bytes = cooked.terrain.to_bytes();
    assert_eq!(
        bytes,
        files.cook(&text).unwrap().terrain.to_bytes(),
        "deterministic"
    );
    assert_eq!(Terrain::from_bytes(&bytes).unwrap(), cooked.terrain);
    for len in (0..bytes.len()).step_by(997) {
        assert!(Terrain::from_bytes(&bytes[..len]).is_err(), "{len} bytes");
    }
    let mut bad = bytes.clone();
    bad[0] ^= 1;
    assert!(Terrain::from_bytes(&bad).is_err());
    let mut bad = bytes;
    bad.push(0);
    assert!(Terrain::from_bytes(&bad).is_err());
}
