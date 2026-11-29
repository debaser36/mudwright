//! A glTF file's materials cooked to material sub-assets, and the material kind's load
//! function and placeholder (ENG-REN, Asset kinds).

use mudwright_assets::{AssetId, AssetRef, CookResult};
use mudwright_core::Handle;
use mudwright_core::math::Vec4;

use super::*;
use crate::material::{AlphaMode, MaterialAsset, TextureSlot, material_kind};
use crate::texture::{TextureData, TextureFormat, texture_kind};

/// A 16×16 PNG of one texel value.
fn png(texel: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = ::png::Encoder::new(&mut out, 16, 16);
    encoder.set_color(::png::ColorType::Rgba);
    encoder.set_depth(::png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let data: Vec<u8> = (0..256).flat_map(|_| texel).collect();
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
    out
}

/// `models/test.gltf` with four materials and three primitives: `Gold` with an external base
/// color texture, an embedded normal map, and a JPEG emissive texture; `Leaves`, masked;
/// `Glass`, blended; and an unnamed one. The primitives use `Gold`, `Glass`, and none.
fn materials_gltf() -> Builder {
    let mut b = Builder::new();
    let (p, i) = strip(2);
    let mut prims = Vec::new();
    for material in [Some(0), Some(2), None] {
        let mut prim = b.primitive(&p, &i);
        if let Some(m) = material {
            prim["material"] = json!(m);
        }
        prims.push(prim);
    }
    let m = b.mesh("Statue", prims);
    b.node(json!({"name": "Statue", "mesh": m}), true);
    let normal = png([128, 128, 255, 255]);
    while !b.bin.len().is_multiple_of(4) {
        b.bin.push(0);
    }
    let view = b.push(
        "bufferViews",
        json!({"buffer": 0, "byteOffset": b.bin.len(), "byteLength": normal.len()}),
    );
    b.bin.extend(normal);
    b.json["images"] = json!([
        {"uri": "../textures/gold.png"},
        {"name": "Gold_Normal", "bufferView": view, "mimeType": "image/png"},
        {"uri": "glow.jpg"},
    ]);
    b.json["textures"] = json!([{"source": 0}, {"source": 1}, {"source": 2}]);
    b.json["materials"] = json!([
        {
            "name": "Gold",
            "pbrMetallicRoughness": {
                "baseColorFactor": [1.0, 0.8, 0.3, 1.0],
                "baseColorTexture": {"index": 0},
                "metallicFactor": 0.9,
                "roughnessFactor": 0.3,
            },
            "normalTexture": {"index": 1, "scale": 0.5},
            "occlusionTexture": {"index": 1, "strength": 0.7},
            "emissiveTexture": {"index": 2},
            "emissiveFactor": [0.1, 0.0, 0.0],
        },
        {"name": "Leaves", "alphaMode": "MASK", "alphaCutoff": 0.4},
        {"name": "Glass", "alphaMode": "BLEND", "pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 0.25]}},
        {},
    ]);
    b
}

fn cook_with_materials(dir: &Dir) -> CookReport {
    let mut kinds = KindRegistry::new();
    kinds.register(mesh_kind());
    kinds.register(material_kind());
    kinds.register(texture_kind());
    Cooker::new(&kinds, &dir.0).cook_all()
}

fn asset<'a>(result: &'a CookResult, name: &str) -> &'a mudwright_assets::CookedAsset {
    result.assets.iter().find(|a| a.name == name).unwrap()
}

fn material(result: &CookResult, name: &str) -> MaterialAsset {
    let a = asset(result, name);
    assert_eq!(a.kind, material_kind().id(), "{name}");
    let value = (material_kind().load.unwrap())(0, a.parts[0].clone().into()).unwrap();
    value.downcast_ref::<MaterialAsset>().unwrap().clone()
}

fn r(text: &str) -> AssetRef {
    AssetRef::parse(text).unwrap()
}

// req: ENG-REN-001
#[test]
fn gltf_materials_cook_to_material_sub_assets_with_their_factors_alpha_modes_and_textures() {
    let dir = Dir::new();
    let b = materials_gltf();
    dir.write("models/test.gltf", &b.gltf("test.bin"));
    dir.write("models/test.bin", &b.bin);
    std::fs::create_dir_all(dir.0.join("textures")).unwrap();
    dir.write("textures/gold.png", &png([255, 200, 80, 255]));
    let report = cook_with_materials(&dir);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let result = report
        .results
        .values()
        .find(|r| r.file == Path::new("models/test.gltf"))
        .unwrap();
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("`Gold`") && w.contains("Emissive") && w.contains("PNG")),
        "{:?}",
        result.warnings
    );

    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("`Gold_Normal`") && w.contains("cooks as Normal")),
        "{:?}",
        result.warnings
    );

    let gold = material(result, "models/test#gold");
    assert_eq!(gold.material.base_color, Vec4::new(1.0, 0.8, 0.3, 1.0));
    assert_eq!(
        (
            gold.material.metallic,
            gold.material.roughness,
            gold.material.normal_scale,
            gold.material.occlusion_strength
        ),
        (0.9, 0.3, 0.5, 0.7)
    );
    assert_eq!(gold.material.emissive.x, 0.1);
    assert_eq!(gold.material.alpha, AlphaMode::Opaque);
    assert_eq!(
        gold.texture(TextureSlot::BaseColor),
        Some(&r("textures/gold"))
    );
    assert_eq!(
        gold.texture(TextureSlot::Normal),
        Some(&r("models/test#gold_normal"))
    );
    assert_eq!(
        gold.texture(TextureSlot::Occlusion),
        Some(&r("models/test#gold_normal"))
    );
    assert_eq!(gold.texture(TextureSlot::MetallicRoughness), None);
    assert_eq!(gold.texture(TextureSlot::Emissive), None);
    // The material depends on its textures, so it is ready only once they are.
    let mut deps = asset(result, "models/test#gold").dependencies.clone();
    deps.sort();
    let mut want = vec![
        AssetId::of("textures/gold"),
        r("models/test#gold_normal").id(),
    ];
    want.sort();
    assert_eq!(deps, want);

    // glTF's defaults, and its alpha modes.
    let leaves = material(result, "models/test#leaves");
    assert_eq!(leaves.material.alpha, AlphaMode::Mask { cutoff: 0.4 });
    assert_eq!(leaves.material.base_color, Vec4::ONE);
    assert_eq!(
        (leaves.material.metallic, leaves.material.roughness),
        (1.0, 1.0)
    );
    let glass = material(result, "models/test#glass");
    assert_eq!(glass.material.alpha, AlphaMode::Blend);
    assert_eq!(glass.material.base_color.w, 0.25);
    assert_eq!(
        material(result, "models/test#material_3").textures,
        <[Option<AssetRef>; 5]>::default()
    );

    // The embedded image is a texture sub-asset, cooked as its first slot's usage, a normal map.
    let image = asset(result, "models/test#gold_normal");
    assert_eq!(image.kind, texture_kind().id());
    let value = (texture_kind().load.unwrap())(0, image.parts[0].clone().into()).unwrap();
    assert_eq!(
        value.downcast_ref::<TextureData>().unwrap().format,
        TextureFormat::Bc5
    );

    // Each primitive names its material, and the mesh depends on the materials it uses.
    let mesh = cooked(&report, "test.gltf");
    let of = |p: usize| {
        mesh.primitives[p]
            .material
            .map(|m| &mesh.materials[m as usize])
    };
    assert_eq!(of(0), Some(&r("models/test#gold")));
    assert_eq!(of(1), Some(&r("models/test#glass")));
    assert_eq!(of(2), None);
    let mut deps = asset(result, "models/test").dependencies.clone();
    deps.sort();
    let mut want = vec![r("models/test#gold").id(), r("models/test#glass").id()];
    want.sort();
    assert_eq!(deps, want);

    // Resolved with scene handles, each slot gets its texture's handle.
    let handle = |a: &AssetRef| Handle::new(u32::from(a.path().as_str() == "textures/gold"), 1);
    let resolved = gold.resolve(handle);
    assert_eq!(resolved.textures.base_color, Some(Handle::new(1, 1)));
    assert_eq!(resolved.textures.normal, Some(Handle::new(0, 1)));
    assert_eq!(resolved.textures.emissive, None);
    assert_eq!(resolved.base_color, gold.material.base_color);
}

#[test]
fn a_material_that_doesnt_exist_or_an_unknown_alpha_mode_fails_the_cook() {
    let mut b = materials_gltf();
    b.json["meshes"][0]["primitives"][0]["material"] = json!(9);
    let error = b.import().unwrap_err();
    assert!(error.contains("material 9"), "{error}");
    let mut b = materials_gltf();
    b.json["materials"][1]["alphaMode"] = json!("DITHER");
    let error = b.import().unwrap_err();
    assert!(
        error.contains("`Leaves`") && error.contains("DITHER"),
        "{error}"
    );
}

// req: ENG-REN-033
#[test]
fn a_corrupt_material_fails_to_load_and_its_kind_has_a_placeholder() {
    let kind = material_kind();
    assert!(kind.placeholder);
    let load = kind.load.unwrap();
    let mut asset = MaterialAsset {
        material: crate::material::Material::default(),
        textures: Default::default(),
    };
    asset.textures[TextureSlot::Normal as usize] = Some(r("textures/bricks_n"));
    let bytes = asset.encode();
    let value = load(0, bytes.clone().into()).unwrap();
    assert_eq!(value.downcast_ref::<MaterialAsset>(), Some(&asset));
    // Truncated, with garbage after it, with a bad alpha mode, and not a material at all.
    let mut bad_alpha = bytes.clone();
    bad_alpha[4 + 12 * 4] = 7;
    for corrupt in [
        bytes[..bytes.len() - 1].to_vec(),
        [bytes.clone(), vec![0]].concat(),
        bad_alpha,
        vec![0xde, 0xad, 0xbe, 0xef],
    ] {
        assert!(load(0, corrupt.into()).is_err());
    }
}
