//! Source files at their kinds' size limits cook within the cook budget, and files over them
//! fail (ENG-MOD-034; ENG-MOD, Untrusted mod content). With `MUDWRIGHT_COOK_BENCH` set, as on
//! the reference machine in a release build, the files are at the limits and have 60 s each;
//! otherwise each holds a sixteenth of that, since cooks take time in proportion to their
//! files, and has three sixteenths of the time, for the slower machines and the test build of
//! the gate, which optimizes little.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mudwright::{engine_asset_kinds, register_engine_asset_kinds};
use mudwright_assets::{CookInput, Cooker, KindRegistry, MAX_SOURCE_SIZE, RULES_FILE};
use mudwright_terrain::testkit::{fractal, gray16, rgba8, source};
use serde_json::{Value, json};

/// The time one source file at its limits may take.
const BUDGET: Duration = Duration::from_secs(60);

/// A temporary content root, deleted when dropped.
struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mudwright-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, file: &str, bytes: &[u8]) {
        let path = self.0.join("content").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Cooks one source file as a cook job does, into a cook cache: its time and the names of
    /// the kinds it gave assets of.
    fn cook(&self, file: &str) -> Result<(Duration, BTreeSet<String>), String> {
        let mut kinds = KindRegistry::new();
        register_engine_asset_kinds(&mut kinds);
        let cooker = Cooker::new(&kinds, &self.0.join("content")).with_cache(&self.0.join("cache"));
        let start = Instant::now();
        let (result, fresh) = cooker.cook_one(Path::new(file))?;
        let time = start.elapsed();
        assert!(fresh);
        assert_eq!(result.warnings, Vec::<String>::new());
        let cooked = result
            .assets
            .iter()
            .map(|a| kinds.by_id(a.kind).unwrap().name.clone())
            .collect();
        Ok((time, cooked))
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// A noisy opaque image whose PNG stays well under a byte per texel.
fn noise(side: u32, seed: u32) -> Vec<u8> {
    rgba8(side, side, |x, y| {
        let h = hash((x % 4096) | (y % 4096) << 12 | seed << 24);
        match h % 8 {
            0 => [255, 255, 255, 255],
            1 => [0, 255, 0, 0],
            _ => [0; 4],
        }
    })
}

fn glb(mut doc: Value, mut bin: Vec<u8>) -> Vec<u8> {
    bin.resize(bin.len().next_multiple_of(4), 0);
    doc["buffers"] = json!([{"byteLength": bin.len()}]);
    let mut doc = doc.to_string().into_bytes();
    doc.resize(doc.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    let total = 28 + doc.len() + bin.len();
    for word in [2, total as u32, doc.len() as u32, 0x4E4F_534A] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&doc);
    for word in [bin.len() as u32, 0x004E_4942] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&bin);
    out
}

/// A GLB file with a sphere of 2 × `n` × `n` triangles, whose hull keeps every vertex, 2
/// materials with an embedded image of `side` × `side` texels each, and 10 animations of 599 s
/// that turn and move `bones` nodes each.
fn model(n: u32, side: u32, bones: usize) -> Vec<u8> {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut view = |bin: &mut Vec<u8>, bytes: &[u8]| {
        bin.resize(bin.len().next_multiple_of(4), 0);
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend_from_slice(bytes);
        views.len() - 1
    };
    let mut accessor = |view: usize, component: u32, count: u32, ty: &str| {
        accessors.push(
            json!({"bufferView": view, "componentType": component, "count": count, "type": ty}),
        );
        accessors.len() - 1
    };
    let le = |values: &[f32]| -> Vec<u8> { values.iter().flat_map(|x| x.to_le_bytes()).collect() };

    let mut points = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (a, b) = (
                i as f32 / n as f32 * std::f32::consts::TAU,
                j as f32 / n as f32 * std::f32::consts::PI,
            );
            points.extend([b.sin() * a.cos(), b.cos(), b.sin() * a.sin()].map(|x| x * 5.0));
        }
    }
    let mut indices = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * (n + 1) + i;
            for k in [a, a + 1, a + n + 1, a + 1, a + n + 2, a + n + 1] {
                indices.extend(k.to_le_bytes());
            }
        }
    }
    let points = view(&mut bin, &le(&points));
    let points = accessor(points, 5126, (n + 1) * (n + 1), "VEC3");
    let indices = view(&mut bin, &indices);
    let indices = accessor(indices, 5125, n * n * 6, "SCALAR");
    let images: Vec<Value> = (0..2)
        .map(|i| view(&mut bin, &noise(side, i)))
        .map(|v| json!({"bufferView": v, "mimeType": "image/png"}))
        .collect();
    let times = view(&mut bin, &le(&[0.0, 300.0, 599.0]));
    let times = accessor(times, 5126, 3, "SCALAR");
    let turns = view(
        &mut bin,
        &le(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.6, 0.0, 0.8, 0.0, 0.0, 0.0, 1.0]),
    );
    let turns = accessor(turns, 5126, 3, "VEC4");
    let moves = view(
        &mut bin,
        &le(&[0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 0.0, 0.0, 0.0]),
    );
    let moves = accessor(moves, 5126, 3, "VEC3");
    let channels: Vec<Value> = (1..=bones)
        .flat_map(|node| {
            [
                json!({"sampler": 0, "target": {"node": node, "path": "rotation"}}),
                json!({"sampler": 1, "target": {"node": node, "path": "translation"}}),
            ]
        })
        .collect();
    let animations: Vec<Value> = (0..10)
        .map(|i| {
            json!({"name": format!("a{i}"), "channels": channels, "samplers": [
                {"input": times, "output": turns},
                {"input": times, "output": moves},
            ]})
        })
        .collect();
    let mut nodes = vec![json!({"name": "ball", "mesh": 0})];
    nodes.extend((0..bones).map(|b| json!({"name": format!("b{b}")})));
    glb(
        json!({
            "asset": {"version": "2.0"},
            "bufferViews": views,
            "accessors": accessors,
            "images": images,
            "textures": (0..2).map(|i| json!({"source": i})).collect::<Vec<_>>(),
            "materials": (0..2)
                .map(|i| json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": i}}}))
                .collect::<Vec<_>>(),
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": points}, "indices": indices, "material": 0},
            ]}],
            "nodes": nodes,
            "animations": animations,
        }),
        bin,
    )
}

/// A 16-bit stereo WAV file's header, for `data` bytes of samples at 48 kHz.
fn wav_header(data: u32) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(48_000u32.to_le_bytes());
    out.extend(192_000u32.to_le_bytes());
    out.extend(4u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    out
}

/// Two tones and noise, `size` bytes of WAV file in all.
fn sound(size: usize) -> Vec<u8> {
    let frames = (size - 44) / 4;
    let mut out = wav_header(frames as u32 * 4);
    for i in 0..frames {
        let t = i as f32;
        let tones = (t * 0.05).sin() * 8000.0 + (t * 0.31).sin() * 3000.0;
        let s = tones + (hash(i as u32) % 2000) as f32;
        out.extend((s as i16).to_le_bytes());
        out.extend(((s * 0.7) as i16).to_le_bytes());
    }
    out
}

/// Writes a terrain of `samples` × `samples` samples with 16 painted layers, whose textures
/// have `side` × `side` texels, and a weight point per sample.
fn write_terrain(root: &Root, samples: u32, side: u32) {
    let heights = gray16(samples, samples, |c, r| {
        (fractal((c % 1024) as f32, (r % 1024) as f32, 100.0) * 100.0 + 20_000.0) as u16
    });
    root.write("t/height.png", &heights);
    for i in 0..4 {
        let weights = rgba8(samples, samples, |x, z| {
            (hash((x / 8) | (z / 8) << 12 | i << 28) & 0x0101_0101).to_le_bytes()
        });
        root.write(&format!("t/w{i}.png"), &weights);
    }
    let layer = noise(side, 0);
    for n in 0..16 {
        root.write(&format!("t/l{n}_color.png"), &layer);
        root.write(&format!("t/l{n}_orm.png"), &layer);
    }
    let top =
        "weight_images = [\"t/w0\", \"t/w1\", \"t/w2\", \"t/w3\"]\nweight_resolution = \"full\"";
    root.write("t/t.terrain", source(top, 16).as_bytes());
}

// req: ENG-MOD-034
#[test]
fn a_source_file_of_every_asset_kind_at_its_size_limits_cooks_within_60_s() {
    let full = std::env::var_os("MUDWRIGHT_COOK_BENCH").is_some();
    // A quarter of a side is a sixteenth of an area.
    let (quarter, sixteenth) = if full { (1, 1) } else { (4, 16) };
    let root = Root::new("cook-limits");
    let limit = MAX_SOURCE_SIZE as usize;

    root.write("a/texture.png", &noise(16_384 / quarter, 0));
    // Halved once, as at full size.
    let rule = format!(
        "[[rule]]\nfiles = \"texture.png\"\nmax_size = {}\n",
        8192 / quarter
    );
    root.write(&format!("a/{RULES_FILE}"), rule.as_bytes());
    root.write(
        "a/model.glb",
        &model(724 / quarter, 8192 / quarter, 100 / sixteenth),
    );
    root.write("a/sound.wav", &sound(limit / sixteenth));
    let mut font = include_bytes!("../../../ui/fonts/SourceSans3-Regular.ttf").to_vec();
    font.resize(limit / sixteenth, 0);
    root.write("a/font.ttf", &font);
    write_terrain(
        &root,
        (8000 / quarter).next_multiple_of(32) + 1,
        8192 / quarter,
    );

    let shared = std::env::var_os("CI").is_some() || std::env::var_os("MUDWRIGHT_SLOT").is_some();
    let bound = match (full, shared) {
        (true, _) => BUDGET,
        (false, false) => BUDGET / 16 * 3,
        (false, true) => BUDGET / 16 * 6,
    };
    let mut covered = BTreeSet::new();
    for file in [
        "a/texture.png",
        "a/model.glb",
        "a/sound.wav",
        "a/font.ttf",
        "t/t.terrain",
    ] {
        let size = std::fs::metadata(root.0.join("content").join(file)).unwrap();
        assert!(size.len() <= MAX_SOURCE_SIZE, "{file}: {}", size.len());
        let (time, kinds) = root.cook(file).unwrap();
        println!("{file}, {} bytes: {time:.2?}, {kinds:?}", size.len());
        assert!(time <= bound, "{file} took {time:?}, over {bound:?}");
        covered.extend(kinds);
    }
    let every: BTreeSet<String> = engine_asset_kinds().into_iter().map(|k| k.name).collect();
    assert_eq!(covered, every);
}

/// The errors of cooking `bytes` as `file` with every kind that takes it.
fn refused(file: &str, bytes: &[u8]) -> String {
    let ext = Path::new(file).extension().unwrap().to_str().unwrap();
    let kinds = engine_asset_kinds();
    let kind = kinds.iter().find(|k| k.extensions.iter().any(|e| e == ext));
    let kind = kind.unwrap();
    let input = CookInput {
        bytes,
        file: Path::new(file),
        settings: &kind.settings,
    };
    (kind.cook)(&input, &|_| None).unwrap_err()
}

// req: ENG-MOD-034
#[test]
fn a_source_file_over_the_size_limit_fails_naming_it_before_it_is_read() {
    let root = Root::new("cook-source-limit");
    root.write("a/font.ttf", b"");
    // A sparse file: reading it would be the only cost.
    let file = std::fs::File::create(root.0.join("content/a/font.ttf")).unwrap();
    file.set_len(MAX_SOURCE_SIZE + 1).unwrap();
    let error = root.cook("a/font.ttf").unwrap_err();
    assert!(error.starts_with("a/font.ttf: "), "{error}");
    assert!(error.contains("268435457 bytes, over the limit"), "{error}");
}

// req: ENG-MOD-034
#[test]
fn a_gltf_file_whose_nodes_place_more_than_its_limits_fails_from_its_declared_counts() {
    let file = |nodes: usize, triangles: u32| {
        glb(
            json!({
                "accessors": [{"count": 3, "type": "VEC3", "componentType": 5126},
                              {"count": triangles * 3, "type": "SCALAR", "componentType": 5125}],
                "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
                "nodes": vec![json!({"mesh": 0}); nodes],
            }),
            vec![0; 36],
        )
    };
    let error = refused("a/m.glb", &file(16_385, 1));
    assert!(error.contains("16385 nodes, over the limit"), "{error}");
    // One small mesh placed often is as much work as one large mesh.
    let error = refused("a/m.glb", &file(1025, 1024));
    assert!(error.contains("more than 1048576 triangles"), "{error}");
}

// req: ENG-MOD-034
#[test]
fn a_gltf_file_whose_images_share_bytes_fails_past_their_texels_together() {
    // 3 images of 8,192 × 8,192 texels in one buffer view, where 2 fit.
    let mut png = rgba8(1, 1, |_, _| [0; 4]);
    png[16..20].copy_from_slice(&8192u32.to_be_bytes());
    png[20..24].copy_from_slice(&8192u32.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    let doc = json!({
        "bufferViews": [{"buffer": 0, "byteLength": png.len()}],
        "images": vec![json!({"bufferView": 0}); 3],
        "textures": (0..3).map(|i| json!({"source": i})).collect::<Vec<_>>(),
        "materials": (0..3)
            .map(|i| json!({"normalTexture": {"index": i}}))
            .collect::<Vec<_>>(),
    });
    let error = refused("a/m.glb", &glb(doc, png));
    assert!(error.contains("more than 134217728 texels"), "{error}");
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
        })
    })
}

// req: ENG-MOD-034
#[test]
fn a_sound_longer_than_the_limit_fails_from_its_declared_length() {
    let error = refused("a/s.wav", &wav_header((1 << 28) + 4));
    assert!(error.contains("longer than 134217728 samples"), "{error}");
}

// req: ENG-MOD-034
#[test]
fn animations_past_the_keys_a_file_may_resample_to_fail_and_the_others_cook() {
    // 2,100 nodes turning for 599 s each: 2,100 × 17,971 keys, then one more animation.
    let times = [0.0f32, 599.0];
    let turns = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.6, 0.0, 0.8];
    let bin: Vec<u8> = times
        .iter()
        .chain(&turns)
        .flat_map(|x| x.to_le_bytes())
        .collect();
    let channels = |nodes: std::ops::Range<usize>| -> Vec<Value> {
        nodes
            .map(|node| json!({"sampler": 0, "target": {"node": node, "path": "rotation"}}))
            .collect()
    };
    let sampler = json!([{"input": 0, "output": 1}]);
    let doc = json!({
        "bufferViews": [{"buffer": 0, "byteLength": 8}, {"buffer": 0, "byteOffset": 8}],
        "accessors": [{"bufferView": 0, "count": 2, "type": "SCALAR", "componentType": 5126},
                      {"bufferView": 1, "count": 2, "type": "VEC4", "componentType": 5126}],
        "nodes": (0..2100).map(|i| json!({"name": format!("b{i}")})).collect::<Vec<_>>(),
        "animations": [
            {"name": "long", "channels": channels(0..2100), "samplers": sampler},
            {"name": "short", "channels": channels(0..1), "samplers": sampler},
        ],
    });
    let bytes = glb(doc, bin);
    let kind = engine_asset_kinds()
        .into_iter()
        .find(|k| k.name == "animation_clip");
    let kind = kind.unwrap();
    let input = CookInput {
        bytes: &bytes,
        file: Path::new("a/m.glb"),
        settings: &kind.settings,
    };
    let out = (kind.cook)(&input, &|_| None).unwrap();
    assert_eq!(out.assets.len(), 2);
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    assert!(out.warnings[0].contains("`long`"), "{}", out.warnings[0]);
    assert!(
        out.warnings[0].contains("more than 36000000 keys"),
        "{}",
        out.warnings[0]
    );
}
