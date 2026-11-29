//! The terrain's color map (ENG-TER-035): cooked from the layers' textures as a texture
//! sub-asset of the terrain, loaded with it and given to the scene, and cooked again in place
//! when a layer's texture changes (ENG-TER, Hot reload).

use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetId, AssetRef};
use mudwright_render::{Scene, TextureData, TextureFormat, TextureHandle};
use mudwright_terrain::testkit::{gray16, layer, rgba8, weight_pngs};

use super::TerrainStage;
use super::reload_tests::{developing, frame, until};
use crate::models::Models;
use crate::testkit::{Dir, Fixture, within_budget};

/// The test terrain's grid: 257 samples per side at 1 m, centered on the origin, so its color
/// map of one texel per 2 m has 128 × 128 texels, all of them in the texture's base part.
const SAMPLES: u32 = 257;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];

/// Writes a layer's base color texture: solid `color`.
fn write_color(src: &Dir, n: usize, color: [u8; 4]) {
    let png = rgba8(16, 16, |_, _| color);
    std::fs::write(src.0.join(format!("t/l{n}_color.png")), png).unwrap();
}

/// Writes the terrain `terrain/vale`, painted with layer 0 on its western half and layer 1 on
/// its eastern half, whose base color textures are `colors` and whose `orm` textures have
/// roughness 0.25 and 0.75.
fn write_terrain(src: &Dir, colors: [[u8; 4]; 2]) {
    std::fs::create_dir_all(src.0.join("terrain")).unwrap();
    std::fs::create_dir_all(src.0.join("t")).unwrap();
    // Half weight resolution: 129 points per side, 2 m apart; point 64 lies on the border.
    let points = (SAMPLES - 1) / 2 + 1;
    let [weights] = <[Vec<u8>; 1]>::try_from(weight_pngs(points, 1, |x, _| {
        if x < points / 2 {
            vec![255, 0, 0, 0]
        } else {
            vec![0, 255, 0, 0]
        }
    }))
    .unwrap();
    let source = format!(
        "heightmap = \"t/height\"\nheight_range = [-20.0, 380.0]\nweight_images = [\"t/w0\"]\n{}{}",
        layer(0, ""),
        layer(1, "")
    );
    let write = |file: &str, bytes: Vec<u8>| std::fs::write(src.0.join(file), bytes).unwrap();
    write("terrain/vale.terrain", source.into_bytes());
    write("t/height.png", gray16(SAMPLES, SAMPLES, |_, _| 3277));
    write("t/w0.png", weights);
    for (n, (color, roughness)) in colors.into_iter().zip([64, 191]).enumerate() {
        write_color(src, n, color);
        write(
            &format!("t/l{n}_orm.png"),
            rgba8(16, 16, |_, _| [255, roughness, 0, 255]),
        );
        write(
            &format!("t/l{n}_normal.png"),
            rgba8(16, 16, |_, _| [128, 128, 255, 255]),
        );
    }
}

fn color_map_id() -> AssetId {
    AssetRef::parse("terrain/vale#color_map").unwrap().id()
}

/// The color map as it is loaded: a texture sub-asset of the terrain.
fn color_map(f: &Fixture) -> Arc<TextureData> {
    f.assets
        .value(color_map_id())
        .expect("the color map is loaded")
        .downcast::<TextureData>()
        .expect("a texture")
}

/// One BC7 block in mode 6, the one mode render's encoder writes, decoded to its 16 texels.
fn decode_bc7(block: &[u8; 16]) -> [[u8; 4]; 16] {
    const WEIGHTS: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
    let bits = u128::from_le_bytes(*block);
    assert_eq!(bits & 0x7f, 1 << 6, "mode 6");
    let field = |at: u32, n: u32| ((bits >> at) & ((1 << n) - 1)) as u32;
    let p = [field(63, 1), field(64, 1)];
    let e: [[u32; 4]; 2] = std::array::from_fn(|i| {
        std::array::from_fn(|c| field(7 + 14 * c as u32 + 7 * i as u32, 7) * 2 + p[i])
    });
    std::array::from_fn(|t| {
        let index = if t == 0 {
            field(65, 3)
        } else {
            field(68 + 4 * (t as u32 - 1), 4)
        };
        let w = WEIGHTS[index as usize];
        std::array::from_fn(|c| (((64 - w) * e[0][c] + w * e[1][c] + 32) >> 6) as u8)
    })
}

/// A color map's finest level, decoded: its texels row by row.
fn texels(data: &TextureData) -> Vec<[u8; 4]> {
    assert_eq!(data.format, TextureFormat::Bc7Srgb);
    assert_eq!(data.base, 0, "level 0 is in the base part");
    let w = data.width;
    let mut out = vec![[0; 4]; (w * data.height) as usize];
    for (b, block) in data.levels[0].as_chunks::<16>().0.iter().enumerate() {
        let (bx, by) = (b as u32 % (w / 4), b as u32 / (w / 4));
        for (t, texel) in decode_bc7(block).into_iter().enumerate() {
            let (x, y) = (bx * 4 + t as u32 % 4, by * 4 + t as u32 / 4);
            out[(y * w + x) as usize] = texel;
        }
    }
    out
}

/// Whether a texel has `color` and `roughness` within 4/255.
fn near(texel: [u8; 4], color: [u8; 4], roughness: f32) -> bool {
    let close = |a: u8, b: f32| (f32::from(a) - b).abs() <= 4.0;
    (0..3).all(|c| close(texel[c], f32::from(color[c]))) && close(texel[3], roughness * 255.0)
}

/// Checks every texel more than 4 m inside each half against that half's color and roughness.
fn check_halves(data: &TextureData, west: [u8; 4], east: [u8; 4]) {
    let texels = texels(data);
    for r in 0..data.height {
        for c in 0..data.width {
            // The texel's center, in meters from the grid's western edge, whose middle is 128 m.
            let x = c as f32 * 2.0 + 1.0;
            let t = texels[(r * data.width + c) as usize];
            if x < 124.0 {
                assert!(near(t, west, 0.25), "texel ({c}, {r}): {t:?}");
            } else if x > 132.0 {
                assert!(near(t, east, 0.75), "texel ({c}, {r}): {t:?}");
            }
        }
    }
}

/// The development fixture for the painted terrain, once its region's terrain is loaded.
fn loaded(src: &Dir) -> (Fixture, mudwright_ecs::Schedule, Models) {
    let (mut f, mut schedule) = developing(src, true);
    let mut models = Models::new();
    f.update(0.0);
    until(&mut f, &mut schedule, &mut models, |f| {
        f.streaming.terrain_stage() == Some(TerrainStage::Loaded)
    });
    // One more frame shows the loaded terrain with its textures.
    frame(&mut f, &mut schedule, &mut models);
    (f, schedule, models)
}

fn scene_color_map(f: &Fixture) -> Option<TextureHandle> {
    f.world.resource::<Scene>().terrain_textures.color_map
}

// req: ENG-TER-035
#[test]
fn a_terrain_painted_in_halves_loads_its_color_map_as_a_texture_sub_asset_showing_each_half() {
    let src = Dir::new();
    write_terrain(&src, [RED, BLUE]);
    let (f, _, models) = loaded(&src);
    // The color map loaded with the terrain, as its dependency, as a texture of one texel per
    // 2 m over the 256 m grid.
    let data = color_map(&f);
    assert_eq!((data.width, data.height), (128, 128));
    check_halves(&data, RED, BLUE);
    // The scene shades distant ground with it.
    let h = scene_color_map(&f).expect("the scene's color map");
    assert_eq!(f.world.resource::<Scene>().texture(h).unwrap().width, 128);
    assert!(Arc::ptr_eq(&models.queued_texture(h).unwrap(), &data));
}

// req: ENG-TER-021
#[test]
fn a_changed_layer_base_color_texture_changes_the_color_maps_color_for_that_layer_within_5_s() {
    let src = Dir::new();
    write_terrain(&src, [RED, BLUE]);
    let (mut f, mut schedule, mut models) = loaded(&src);
    let h = scene_color_map(&f).unwrap();
    let old = color_map(&f);

    // Layer 1, the eastern half, is saved green.
    write_color(&src, 1, GREEN);
    let saved = Instant::now();
    f.assets.check_sources();
    until(&mut f, &mut schedule, &mut models, |f| {
        // Play goes on with the terrain loaded.
        assert_eq!(f.streaming.terrain_stage(), Some(TerrainStage::Loaded));
        !Arc::ptr_eq(&color_map(f), &old)
    });
    // The scene's color map takes the new version under its handle.
    let mut frames = 0;
    while models
        .queued_texture(h)
        .is_none_or(|d| Arc::ptr_eq(&d, &old))
    {
        assert!(frames < 100, "the scene never takes the new color map");
        frame(&mut f, &mut schedule, &mut models);
        frames += 1;
    }
    within_budget(
        "the color map's new color for the layer",
        saved.elapsed(),
        Duration::from_secs(5),
    );
    let new = color_map(&f);
    check_halves(&new, RED, GREEN);
    assert_eq!(scene_color_map(&f), Some(h));
    assert!(Arc::ptr_eq(&models.queued_texture(h).unwrap(), &new));
}
