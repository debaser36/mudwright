//! Materials' textures drawn by the opaque passes, and the placeholders of failed textures and
//! materials (ENG-REN, Materials, Asset kinds).

use mudwright_core::math::{Vec3, Vec4};

use crate::gpu::Gpu;
use crate::material::{Material, MaterialTextures};
use crate::mesh::MeshData;
use crate::opaque::tests::{ASPECT, OUTPUT, instance, point, quad, settings, with_mesh};
use crate::passes::Passes;
use crate::residency::TextureHandle;
use crate::scene::Scene;
use crate::testing::{assert_no_gpu_errors, gpu, read_f16, read_rgba8};
use crate::texture::{TextureData, TextureUsage, cook_texture, texture_kind};

/// A PNG of `side`×`side` texels of one value.
fn png(side: u32, texel: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let data: Vec<u8> = (0..side * side).flat_map(|_| texel).collect();
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
    out
}

/// A cooked 16×16 texture of one value, its base part registered and uploaded.
fn texture(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    texel: [u8; 4],
    usage: TextureUsage,
) -> TextureHandle {
    let (data, _, _) = cook_texture(&png(16, texel), usage, 16).unwrap();
    let h = scene.add_texture(data.info());
    passes.upload_texture(gpu, h, &data);
    h
}

fn srgb_to_linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Draws one frame, with the default sky's directional light, and returns the 3D image's RGB
/// values before post-processing.
fn draw_hdr(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec<f32> {
    let prepared = scene.prepare(ASPECT, &settings());
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let image = passes.image().unwrap().clone();
    read_f16(gpu, &image, 4)
        .chunks(4)
        .flat_map(|p| p[..3].to_vec())
        .collect()
}

/// The mean of `|a - b|` over the mean of `b`.
fn relative_error(a: &[f32], b: &[f32]) -> f32 {
    let diff: f32 = a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum();
    let total: f32 = b.iter().map(|y| y.abs()).sum();
    diff / total.max(f32::EPSILON)
}

/// A 30×20 m wall 10 m ahead, which fills the view, with a light off to its side.
fn wall_scene(gpu: &mut Gpu, passes: &mut Passes, wall: &MeshData) -> (Scene, crate::MeshHandle) {
    let (mut scene, mesh) = with_mesh(gpu, passes, wall);
    scene.add_light(point(Vec3::new(4.0, 2.0, -8.0), Vec3::ONE, 40.0, 30.0));
    (scene, mesh)
}

// req: ENG-REN-001
#[test]
#[ignore = "device: GPU"]
fn each_texture_multiplies_its_factor_as_gltf_defines() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = wall_scene(&mut gpu, &mut passes, &quad(30.0, 20.0));
    let (base, rough, metal, glow) = (188, 153, 77, 128);
    let textures = MaterialTextures {
        base_color: Some(texture(
            &mut gpu,
            &mut passes,
            &mut scene,
            [base, base, base, 255],
            TextureUsage::Color,
        )),
        metallic_roughness: Some(texture(
            &mut gpu,
            &mut passes,
            &mut scene,
            [0, rough, metal, 255],
            TextureUsage::Data,
        )),
        emissive: Some(texture(
            &mut gpu,
            &mut passes,
            &mut scene,
            [glow, glow, glow, 255],
            TextureUsage::Color,
        )),
        ..MaterialTextures::default()
    };
    let textured = Material {
        base_color: Vec4::new(1.0, 0.8, 1.0, 1.0),
        metallic: 1.0,
        roughness: 1.0,
        emissive: Vec3::splat(0.5),
        textures,
        ..Material::default()
    };
    let b = srgb_to_linear(base);
    let factors = Material {
        base_color: Vec4::new(b, 0.8 * b, b, 1.0),
        metallic: f32::from(metal) / 255.0,
        roughness: f32::from(rough) / 255.0,
        emissive: Vec3::splat(0.5 * srgb_to_linear(glow)),
        ..Material::default()
    };
    let material = scene.add_material(textured);
    scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -10.0), material));
    let with_textures = draw_hdr(&mut gpu, &mut passes, &mut scene);
    scene.update_material(material, factors);
    let with_factors = draw_hdr(&mut gpu, &mut passes, &mut scene);
    assert_no_gpu_errors(&gpu);
    let error = relative_error(&with_textures, &with_factors);
    assert!(error < 0.02, "relative error {error}");

    // Without its textures, the material is its factors alone: much brighter here.
    scene.update_material(
        material,
        Material {
            textures: MaterialTextures::default(),
            ..textured
        },
    );
    let untextured = draw_hdr(&mut gpu, &mut passes, &mut scene);
    assert!(relative_error(&untextured, &with_factors) > 0.2);
}

// req: ENG-REN-001
#[test]
#[ignore = "device: GPU"]
fn a_normal_texture_tilts_the_normal_as_the_same_tilt_in_the_geometry_does() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    // Tilted 30° toward +X, then toward +Y: X and Y of the stored normal, in the tangent frame
    // of the quad's texture coordinates, whose U runs along +X and V down.
    for (stored, tilt) in [
        ([191, 128, 221, 255], Vec3::new(0.5, 0.0, 0.866)),
        ([128, 191, 221, 255], Vec3::new(0.0, 0.5, 0.866)),
    ] {
        let (mut scene, flat) = wall_scene(&mut gpu, &mut passes, &quad(30.0, 20.0));
        let normal = texture(
            &mut gpu,
            &mut passes,
            &mut scene,
            stored,
            TextureUsage::Normal,
        );
        let grey = Material {
            base_color: Vec4::new(0.6, 0.6, 0.6, 1.0),
            metallic: 0.0,
            roughness: 0.5,
            ..Material::default()
        };
        let mapped = scene.add_material(Material {
            textures: MaterialTextures {
                normal: Some(normal),
                ..MaterialTextures::default()
            },
            ..grey
        });
        let h = scene.add_instance(instance(flat, Vec3::new(0.0, 0.0, -10.0), mapped));
        let with_texture = draw_hdr(&mut gpu, &mut passes, &mut scene);

        let mut tilted = quad(30.0, 20.0);
        for v in &mut tilted.primitives[0].levels[0].vertices {
            v.normal = tilt.normalize();
        }
        let tilted_mesh = scene.add_mesh(tilted.info());
        passes.upload_mesh(&mut gpu, tilted_mesh, &tilted);
        let plain = scene.add_material(grey);
        scene.remove_instance(h);
        scene.add_instance(instance(tilted_mesh, Vec3::new(0.0, 0.0, -10.0), plain));
        let with_geometry = draw_hdr(&mut gpu, &mut passes, &mut scene);
        assert_no_gpu_errors(&gpu);
        let error = relative_error(&with_texture, &with_geometry);
        assert!(error < 0.02, "tilt {tilt}: relative error {error}");
    }
}

// req: ENG-REN-001
#[test]
#[ignore = "device: GPU"]
fn the_occlusion_texture_darkens_ambient_light_by_its_strength() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(30.0, 20.0));
    let black = texture(
        &mut gpu,
        &mut passes,
        &mut scene,
        [0, 0, 0, 255],
        TextureUsage::Mask,
    );
    let occluded = |strength| Material {
        base_color: Vec4::new(0.6, 0.6, 0.6, 1.0),
        metallic: 0.0,
        roughness: 0.8,
        textures: MaterialTextures {
            occlusion: Some(black),
            ..MaterialTextures::default()
        },
        occlusion_strength: strength,
        ..Material::default()
    };
    let material = scene.add_material(occluded(0.0));
    scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -10.0), material));
    let mut mean = |strength| {
        scene.update_material(material, occluded(strength));
        let image = draw_hdr(&mut gpu, &mut passes, &mut scene);
        image.iter().sum::<f32>() / image.len() as f32
    };
    let (none, half, full) = (mean(0.0), mean(0.5), mean(1.0));
    assert_no_gpu_errors(&gpu);
    let ambient = none - full;
    assert!(ambient > 0.01 * none, "{none} {full}");
    // Only the ambient part goes, and strength 0.5 takes half of it.
    assert!(full > 0.0, "the directional light remains");
    let halfway = (none - half) / ambient;
    assert!((halfway - 0.5).abs() < 0.02, "{halfway}");
}

/// How many output pixels are magenta and how many dark: the checkerboard's two squares.
fn checkerboard_pixels(image: &[[u8; 4]]) -> (usize, usize) {
    let magenta = image
        .iter()
        .filter(|p| p[0] > 40 && p[2] > 40 && p[1] < p[0] / 2)
        .count();
    let dark = image
        .iter()
        .filter(|p| p[0].max(p[1]).max(p[2]) < 24)
        .count();
    (magenta, dark)
}

fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec<[u8; 4]> {
    let prepared = scene.prepare(ASPECT, &settings());
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let output = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &output)
}

// req: ENG-REN-033
#[test]
#[ignore = "device: GPU"]
fn a_failed_texture_or_material_draws_the_checkerboard() {
    let kind = texture_kind();
    assert!(kind.placeholder);
    assert!((kind.load.unwrap())(0, vec![0xde, 0xad, 0xbe, 0xef].into()).is_err());

    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(30.0, 20.0));
    scene.add_light(point(Vec3::new(0.0, 0.0, -6.0), Vec3::ONE, 60.0, 30.0));
    let lit = |gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene| {
        let image = draw(gpu, passes, scene);
        checkerboard_pixels(&image)
    };
    let quarter = (OUTPUT.0 * OUTPUT.1 / 4) as usize;
    let is_checkerboard = |(magenta, black): (usize, usize)| magenta > quarter && black > quarter;

    // A texture that failed to load: its owner uploads the kind's placeholder in its place.
    let failed = scene.add_texture(TextureData::placeholder().info());
    passes.upload_texture(&mut gpu, failed, &TextureData::placeholder());
    let white = Material {
        metallic: 0.0,
        ..Material::default()
    };
    let material = scene.add_material(Material {
        textures: MaterialTextures {
            base_color: Some(failed),
            ..MaterialTextures::default()
        },
        ..white
    });
    let h = scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -10.0), material));
    let counts = lit(&mut gpu, &mut passes, &mut scene);
    assert!(is_checkerboard(counts), "failed texture: {counts:?}");

    // The material alone, white, has no checkerboard.
    scene.update_material(material, white);
    let (magenta, _) = lit(&mut gpu, &mut passes, &mut scene);
    assert_eq!(magenta, 0, "white material");

    // A texture that isn't uploaded draws the checkerboard too.
    let missing = scene.add_texture(TextureData::placeholder().info());
    scene.update_material(
        material,
        Material {
            textures: MaterialTextures {
                base_color: Some(missing),
                ..MaterialTextures::default()
            },
            ..white
        },
    );
    let counts = lit(&mut gpu, &mut passes, &mut scene);
    assert!(is_checkerboard(counts), "missing texture: {counts:?}");

    // A material that failed to load leaves no material: the placeholder material, the
    // standard material with the checkerboard texture.
    scene.remove_instance(h);
    let mut no_material = instance(wall, Vec3::new(0.0, 0.0, -10.0), material);
    no_material.materials = std::sync::Arc::from([]);
    scene.add_instance(no_material);
    let counts = lit(&mut gpu, &mut passes, &mut scene);
    assert!(is_checkerboard(counts), "placeholder material: {counts:?}");
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-062
#[test]
#[ignore = "device: GPU"]
fn a_swapped_texture_draws_its_new_version_from_the_next_frame() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(30.0, 20.0));
    let red = texture(
        &mut gpu,
        &mut passes,
        &mut scene,
        [255, 0, 0, 255],
        TextureUsage::Color,
    );
    let material = scene.add_material(Material {
        base_color: Vec4::ZERO.with_w(1.0),
        emissive: Vec3::ONE,
        textures: MaterialTextures {
            emissive: Some(red),
            ..MaterialTextures::default()
        },
        ..Material::default()
    });
    let inst = scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -10.0), material));
    let center = (OUTPUT.1 / 2 * OUTPUT.0 + OUTPUT.0 / 2) as usize;
    let [r, g, _, _] = draw(&mut gpu, &mut passes, &mut scene)[center];
    assert!(r > 100 && g < r / 2, "red before: {r}, {g}");

    let memory = gpu.memory();
    let (green, _, _) = cook_texture(&png(16, [0, 255, 0, 255]), TextureUsage::Color, 16).unwrap();
    assert!(scene.update_texture(red, green.info()));
    passes.upload_texture(&mut gpu, red, &green);
    let pending = gpu.pending_releases();
    assert!(pending >= 1, "the old texture waits for its frames");
    let [r, g, _, _] = draw(&mut gpu, &mut passes, &mut scene)[center];
    assert!(g > 100 && r < g / 2, "green after: {r}, {g}");
    assert_eq!(scene.instance(inst).unwrap().materials[0], material);
    gpu.wait_idle();
    assert_eq!(gpu.memory(), memory, "the old texture is freed");
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-022
#[test]
fn a_grading_table_keeps_its_slices_at_coarser_levels_and_other_shapes_are_none() {
    let texture = |format, width, height| TextureData {
        format,
        width,
        height,
        base: 0,
        levels: Vec::new(),
    };
    let table = texture(crate::texture::TextureFormat::Rgba8Srgb, 1024, 32);
    let sides: Vec<_> = (0..=6)
        .map(|level| super::table_side(&table, level))
        .collect();
    assert_eq!(
        sides,
        [Some(32), Some(16), Some(8), Some(4), Some(2), Some(1), None]
    );
    for (format, width, height) in [
        (crate::texture::TextureFormat::Bc7Srgb, 1024, 32),
        (crate::texture::TextureFormat::Rgba8Srgb, 64, 64),
        (crate::texture::TextureFormat::Rgba8Srgb, 2048, 64),
    ] {
        let other = texture(format, width, height);
        assert!((0..4).all(|level| super::table_side(&other, level).is_none()));
    }
}
