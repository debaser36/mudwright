use crate::testkit::{Files, rgba8, source, weight_pngs, with_weights};

use super::*;

/// The files of a 129-sample terrain at `spacing`, at half weight resolution, painted with
/// layer 0 on its western half and layer 1 on its eastern half, whose base color textures are
/// solid red and solid blue and whose `orm` textures have roughness 0.25 and 0.75.
fn halves(spacing: f32) -> (Files, String) {
    let mut files = Files::flat(129);
    // 65 weight points per side; point 32 lies on the border between the halves.
    let images = weight_pngs(65, 1, |x, _| {
        if x < 32 {
            vec![255, 0, 0, 0]
        } else {
            vec![0, 255, 0, 0]
        }
    });
    let weights = with_weights(&mut files, images);
    files.png("t/l0_color", rgba8(16, 16, |_, _| [255, 0, 0, 255]));
    files.png("t/l1_color", rgba8(16, 16, |_, _| [0, 0, 255, 255]));
    // Roughness 0.25 and 0.75 in the green channel: 63.75 and 191.25 of 255.
    files.png("t/l0_orm", rgba8(16, 16, |_, _| [255, 64, 0, 255]));
    files.png("t/l1_orm", rgba8(16, 16, |_, _| [255, 191, 0, 255]));
    (files, source(&format!("spacing = {spacing}\n{weights}"), 2))
}

fn near(texel: [u8; 4], color: [u8; 3], roughness: f32) -> bool {
    let close = |a: u8, b: f32| (f32::from(a) - b).abs() <= 4.0;
    color
        .iter()
        .zip(texel)
        .all(|(&c, t)| close(t, f32::from(c)))
        && close(texel[3], roughness * 255.0)
}

// req: ENG-TER-035
#[test]
fn a_terrain_painted_in_halves_bakes_the_color_and_roughness_of_each_half_one_texel_per_2_m() {
    for spacing in [1.0f32, 2.0] {
        let (files, text) = halves(spacing);
        let cooked = files.cook(&text).unwrap();
        let map = &cooked.color_map;
        let extent = 128.0 * spacing;
        assert_eq!(
            (map.width, map.height),
            ((extent / 2.0) as u32, (extent / 2.0) as u32)
        );
        assert_eq!(map.texels.len(), (map.width * map.height) as usize);
        let half = extent / 2.0;
        for r in 0..map.height {
            for c in 0..map.width {
                // The texel's center, in meters from the grid's western edge.
                let x = (c as f32 + 0.5) * 2.0;
                let texel = map.texels[(r * map.width + c) as usize];
                if x < half - 4.0 {
                    assert!(
                        near(texel, [255, 0, 0], 0.25),
                        "{spacing} m: texel ({c}, {r}) {texel:?}"
                    );
                } else if x > half + 4.0 {
                    assert!(
                        near(texel, [0, 0, 255], 0.75),
                        "{spacing} m: texel ({c}, {r}) {texel:?}"
                    );
                }
            }
        }
        assert!(cooked.warnings.is_empty(), "{:?}", cooked.warnings);
    }
}

// req: ENG-TER-035
#[test]
fn a_layers_look_is_its_textures_mean_color_in_linear_light_and_mean_roughness() {
    let mut files = Files::flat(33);
    // Black and white texels: half the light, which is sRGB 188, not 128.
    files.png(
        "t/l0_color",
        rgba8(8, 8, |c, r| {
            if (c + r) % 2 == 0 {
                [255; 4]
            } else {
                [0, 0, 0, 255]
            }
        }),
    );
    files.png(
        "t/l0_orm",
        rgba8(8, 8, |c, _| [255, if c < 4 { 0 } else { 255 }, 0, 255]),
    );
    let cooked = files.cook(&source("", 1)).unwrap();
    let map = &cooked.color_map;
    assert_eq!((map.width, map.height), (16, 16));
    // Without weight images, everything is layer 0.
    assert!(
        map.texels.iter().all(|t| near(*t, [188, 188, 188], 0.5)),
        "{:?}",
        map.texels[0]
    );
}

// req: ENG-TER-035
#[test]
fn a_missing_layer_texture_bakes_as_the_neutral_surface_and_one_that_doesnt_decode_warns() {
    let mut files = Files::flat(33);
    files.png("t/l0_color", vec![1, 2, 3]);
    let cooked = files.cook(&source("", 1)).unwrap();
    assert!(
        cooked
            .color_map
            .texels
            .iter()
            .all(|t| *t == [188, 188, 188, 230])
    );
    assert_eq!(cooked.warnings.len(), 1, "{:?}", cooked.warnings);
    assert!(
        cooked.warnings[0].contains("t/l0_color"),
        "{}",
        cooked.warnings[0]
    );
    // The orm texture doesn't exist: the asset framework reports the reference, not the bake.
    assert!(!cooked.warnings[0].contains("t/l0_orm"));
    assert!(cooked.images.iter().any(|i| i == "t/l0_orm.png"));
}

// req: ENG-MOD-034
#[test]
fn a_layer_texture_over_8192_texels_on_a_side_bakes_as_the_neutral_surface() {
    let wide = rgba8(MAX_LAYER_SIDE + 1, 1, |_, _| [200, 0, 0, 255]);
    let (look, problems) = LayerLook::of(Some(&wide), None);
    assert_eq!(look, LayerLook::neutral());
    let problem = problems[0].as_deref().unwrap();
    assert!(problem.contains("over the 8192 on a side"), "{problem}");
    let fits = rgba8(MAX_LAYER_SIDE, 1, |_, _| [200, 0, 0, 255]);
    assert_eq!(LayerLook::of(Some(&fits), None).1, [None, None]);
}

#[test]
fn a_side_is_one_texel_per_2_m_in_whole_blocks_of_4() {
    assert_eq!(color_map_side(16.0), 8);
    assert_eq!(color_map_side(8000.0), 4000);
    // 32 cells at 0.7 m: 22.4 m, 12 texels of about 1.9 m.
    assert_eq!(color_map_side(22.4), 12);
}
