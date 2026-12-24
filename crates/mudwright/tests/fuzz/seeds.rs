//! Valid seed inputs for the fuzz targets, built in code so they need no binary fixtures,
//! except the UI crate's bundled font.

use std::num::{NonZeroU8, NonZeroU32};

use mudwright_assets::{ZipEntry, write_zip};
use mudwright_terrain::testkit::{gray16, rgba8, source};
use serde_json::{Value, json};

use super::harness::Input;

/// A glTF document under construction, with its one buffer.
struct Gltf {
    doc: Value,
    bin: Vec<u8>,
}

impl Gltf {
    fn new() -> Self {
        Self {
            doc: json!({
                "asset": {"version": "2.0"},
                "bufferViews": [], "accessors": [], "meshes": [], "nodes": []
            }),
            bin: Vec::new(),
        }
    }

    fn push(&mut self, key: &str, value: Value) -> usize {
        let list = self.doc[key].as_array_mut().unwrap();
        list.push(value);
        list.len() - 1
    }

    fn accessor(&mut self, data: &[u8], component: u32, ty: &str, count: usize) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let view = self.push(
            "bufferViews",
            json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": data.len()}),
        );
        self.bin.extend_from_slice(data);
        self.push(
            "accessors",
            json!({"bufferView": view, "componentType": component, "count": count, "type": ty}),
        )
    }

    fn floats(&mut self, data: &[f32], ty: &str, width: usize) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.accessor(&bytes, 5126, ty, data.len() / width)
    }

    fn u16s(&mut self, data: &[u16], ty: &str, width: usize) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.accessor(&bytes, 5123, ty, data.len() / width)
    }

    /// The JSON with the buffer as the side file `m.bin`, and that file.
    fn gltf(mut self) -> (Vec<u8>, Vec<u8>) {
        self.doc["buffers"] = json!([{"uri": "m.bin", "byteLength": self.bin.len()}]);
        (self.doc.to_string().into_bytes(), self.bin)
    }

    /// The binary form, with the buffer in its BIN chunk.
    fn glb(mut self) -> Vec<u8> {
        self.doc["buffers"] = json!([{"byteLength": self.bin.len()}]);
        let mut doc = self.doc.to_string().into_bytes();
        while !doc.len().is_multiple_of(4) {
            doc.push(b' ');
        }
        let mut bin = self.bin;
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let total = 12 + 8 + doc.len() + 8 + bin.len();
        let mut out = b"glTF".to_vec();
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
}

/// A tetrahedron's corners and triangles.
const CORNERS: [f32; 12] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
const TRIANGLES: [u16; 12] = [0, 2, 1, 0, 3, 2, 0, 1, 3, 1, 2, 3];

/// A skinned, animated tetrahedron with a textured material, and a `UBX_` collision node:
/// something for the mesh, material, collision, and clip cooks each.
fn full() -> Gltf {
    let mut g = Gltf::new();
    let position = g.floats(&CORNERS, "VEC3", 3);
    let normal = g.floats(
        &[0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        "VEC3",
        3,
    );
    let uv = g.floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0], "VEC2", 2);
    let joints = g.u16s(&[0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0], "VEC4", 4);
    let weights = g.floats(
        &[
            1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.25, 0.75, 0.0, 0.0,
        ],
        "VEC4",
        4,
    );
    let indices = g.u16s(&TRIANGLES, "SCALAR", 1);
    let plain_position = g.floats(&CORNERS, "VEC3", 3);
    let mut inverse = vec![0.0f32; 32];
    for m in 0..2 {
        for d in 0..4 {
            inverse[m * 16 + d * 5] = 1.0;
        }
    }
    inverse[16 + 13] = -1.0;
    let inverse = g.floats(&inverse, "MAT4", 16);
    let times = g.floats(&[0.0, 0.5, 1.0], "SCALAR", 1);
    let moves = g.floats(&[0.0, 1.0, 0.0, 0.0, 1.5, 0.0, 0.0, 1.0, 0.0], "VEC3", 3);
    let turns = g.floats(
        &[
            0.0, 0.0, 0.0, 1.0, 0.0, 0.383, 0.0, 0.924, 0.0, 0.0, 0.0, 1.0,
        ],
        "VEC4",
        4,
    );
    g.push(
        "meshes",
        json!({"name": "body", "primitives": [{
            "attributes": {"POSITION": position, "NORMAL": normal, "TEXCOORD_0": uv,
                           "JOINTS_0": joints, "WEIGHTS_0": weights},
            "indices": indices, "material": 0
        }]}),
    );
    g.push(
        "meshes",
        json!({"name": "hull", "primitives": [{
            "attributes": {"POSITION": plain_position}, "indices": indices
        }]}),
    );
    g.push("nodes", json!({"name": "body", "mesh": 0, "skin": 0}));
    g.push("nodes", json!({"name": "root", "children": [2]}));
    g.push(
        "nodes",
        json!({"name": "tip", "translation": [0.0, 1.0, 0.0]}),
    );
    g.push("nodes", json!({"name": "UBX_body", "mesh": 1}));
    g.doc["scene"] = json!(0);
    g.doc["scenes"] = json!([{"nodes": [0, 1, 3]}]);
    g.doc["skins"] = json!([{"joints": [1, 2], "inverseBindMatrices": inverse}]);
    g.doc["animations"] = json!([{
        "name": "wave",
        "samplers": [
            {"input": times, "output": moves, "interpolation": "LINEAR"},
            {"input": times, "output": turns, "interpolation": "STEP"}
        ],
        "channels": [
            {"sampler": 0, "target": {"node": 2, "path": "translation"}},
            {"sampler": 1, "target": {"node": 1, "path": "rotation"}}
        ]
    }]);
    g.doc["materials"] = json!([{
        "name": "stone",
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.8, 0.7, 0.6, 1.0],
            "baseColorTexture": {"index": 0},
            "metallicFactor": 0.0, "roughnessFactor": 0.9
        },
        "normalTexture": {"index": 0, "scale": 1.0},
        "emissiveFactor": [0.1, 0.0, 0.0],
        "alphaMode": "MASK", "alphaCutoff": 0.4, "doubleSided": true
    }]);
    g.doc["textures"] = json!([{"source": 0}]);
    g.doc["images"] = json!([{"uri": "stone.png"}]);
    g
}

/// A static, untextured tetrahedron and its collision node.
fn plain() -> Gltf {
    let mut g = Gltf::new();
    let position = g.floats(&CORNERS, "VEC3", 3);
    let indices = g.u16s(&TRIANGLES, "SCALAR", 1);
    g.push(
        "meshes",
        json!({"primitives": [{"attributes": {"POSITION": position}, "indices": indices}]}),
    );
    g.push(
        "nodes",
        json!({"name": "rock", "mesh": 0, "scale": [2.0, 2.0, 2.0]}),
    );
    g.push("nodes", json!({"name": "UCX_rock", "mesh": 0}));
    g.doc["scene"] = json!(0);
    g.doc["scenes"] = json!([{"nodes": [0, 1]}]);
    g
}

/// glTF seeds: the full and the plain document as JSON with a side buffer, and the full one
/// as GLB.
pub fn gltf() -> Vec<Input> {
    let (doc, bin) = full().gltf();
    let (plain, plain_bin) = plain().gltf();
    vec![
        Input::file("models/m.gltf", doc).with("models/m.bin", bin),
        Input::file("models/m.gltf", plain).with("models/m.bin", plain_bin),
        Input::file("models/m.glb", full().glb()),
    ]
}

/// PNG seeds: color with alpha, gray, and 16-bit gray, of sizes that do and don't divide into
/// compressed blocks.
pub fn png() -> Vec<Input> {
    vec![
        Input::file(
            "textures/t.png",
            rgba8(16, 16, |x, y| [x as u8 * 16, y as u8 * 16, 128, 255]),
        ),
        Input::file(
            "textures/t.png",
            mudwright_terrain::testkit::gray8(7, 5, |x, y| (x * y) as u8),
        ),
        Input::file("textures/t.png", gray16(9, 9, |x, y| (x * 7000 + y) as u16)),
    ]
}

/// A 16-bit PCM WAV file.
fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// A tone of `count` samples per channel.
fn tone(count: usize, channels: usize) -> Vec<i16> {
    (0..count * channels)
        .map(|i| ((i / channels) as f32 * 0.1).sin())
        .map(|s| (s * 12_000.0) as i16)
        .collect()
}

/// An Ogg Vorbis file of a mono tone.
fn ogg(rate: u32, count: usize) -> Vec<u8> {
    let planar: Vec<f32> = tone(count, 1)
        .iter()
        .map(|&s| f32::from(s) / 32_768.0)
        .collect();
    let mut encoder = vorbis_enc::EncoderBuilder::new(
        NonZeroU32::new(rate).unwrap(),
        NonZeroU8::new(1).unwrap(),
        Vec::new(),
    )
    .stream_serial(1)
    .build()
    .unwrap();
    encoder.encode_audio_block([&planar[..]]).unwrap();
    encoder.finish().unwrap()
}

fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in bytes {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// A FLAC file of one mono 16-bit 44.1 kHz frame of `samples`, stored verbatim.
fn flac(samples: &[i16]) -> Vec<u8> {
    let n = samples.len() as u32;
    let mut out = b"fLaC".to_vec();
    // STREAMINFO, the last metadata block: 34 bytes.
    out.extend_from_slice(&[0x80, 0, 0, 34]);
    out.extend_from_slice(&(n as u16).to_be_bytes());
    out.extend_from_slice(&(n as u16).to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    // 20 bits of rate, 3 of channels − 1, 5 of bits per sample − 1, 36 of samples.
    let packed: u64 = (44_100u64 << 44) | (15u64 << 36) | u64::from(n);
    out.extend_from_slice(&packed.to_be_bytes());
    out.extend_from_slice(&[0; 16]);
    // The frame: fixed block size, an 8-bit block size − 1 after the frame number, 44.1 kHz,
    // mono, 16 bits per sample.
    let mut frame = vec![0xFF, 0xF8, 0x69, 0x08, 0x00, (n - 1) as u8];
    frame.push(crc8(&frame));
    // A verbatim subframe.
    frame.push(0x02);
    for s in samples {
        frame.extend_from_slice(&s.to_be_bytes());
    }
    let crc = crc16(&frame);
    frame.extend_from_slice(&crc.to_be_bytes());
    out.extend_from_slice(&frame);
    out
}

/// Sound seeds: WAV in mono and stereo, Ogg Vorbis, and FLAC.
pub fn sound() -> Vec<Input> {
    vec![
        Input::file("sounds/s.wav", wav(22_050, 1, &tone(2_000, 1))),
        Input::file("sounds/s.wav", wav(48_000, 2, &tone(1_000, 2))),
        Input::file("sounds/s.ogg", ogg(22_050, 4_000)),
        Input::file("sounds/s.flac", flac(&tone(192, 1))),
    ]
}

/// Terrain seeds: a plain 33-sample terrain with 2 layers, and one with 4 layers painted by a
/// weight image.
pub fn terrain() -> Vec<Input> {
    let height = gray16(33, 33, |c, r| (c * 900 + r * 400) as u16);
    let weights = rgba8(17, 17, |x, z| {
        [255 - (x * 15) as u8, (x * 15) as u8, z as u8, 0]
    });
    vec![
        Input::file("land/t.terrain", source("", 2).into_bytes())
            .with("t/height.png", height.clone()),
        Input::file(
            "land/t.terrain",
            source("weight_images = [\"t/w0\"]", 4).into_bytes(),
        )
        .with("t/height.png", height)
        .with("t/w0.png", weights),
    ]
}

/// The UI crate's bundled font.
pub fn font() -> Vec<Input> {
    let bytes = include_bytes!("../../../ui/fonts/SourceSans3-Regular.ttf");
    vec![Input::file("fonts/f.ttf", bytes.to_vec())]
}

/// Archive seeds: a mod with a manifest, data content, and a deflated texture, at the root and
/// under a top-level directory beside `__MACOSX`.
pub fn archive() -> Vec<Input> {
    let manifest = b"id = \"m\"\nname = \"M\"\nversion = \"1.0.0\"\n";
    let content = b"[[item]]\nid = \"m:sword\"\nname = \"Sword\"\n";
    let texture = rgba8(8, 8, |x, y| [x as u8, y as u8, 0, 255]);
    let at_root = write_zip(&[
        ZipEntry::stored("mod.toml", manifest),
        ZipEntry::deflated("content/items.toml", content),
        ZipEntry::deflated("textures/t.png", &texture),
    ]);
    let nested = write_zip(&[
        ZipEntry::stored("m/", b""),
        ZipEntry::deflated("m/mod.toml", manifest),
        ZipEntry::stored("m/textures/t.png", &texture),
        ZipEntry::stored("__MACOSX/m/._mod.toml", b"\0\x05\x16\x07"),
    ]);
    vec![Input::file("m.zip", at_root), Input::file("m.zip", nested)]
}

/// Message seeds: the ICU forms the message parser accepts.
pub fn message() -> Vec<Input> {
    [
        "Hello",
        "Hello, {name}!",
        "{count, plural, one {# sword} other {# swords}}",
        "{count, plural, =0 {nothing} one {one item} other {{count} items}}",
        "{gender, select, female {her} male {him} other {them}}",
        "{n, plural, one {# more} other {# more}} and '{'quoted'}'",
        "{kind, select, a {{n, plural, one {an A} other {# As}}} other {none}}",
        "{a}{b} {c}: {d, select, x {{e}} other {}}",
    ]
    .iter()
    .map(|m| Input::file("m.txt", m.as_bytes().to_vec()))
    .collect()
}

fn texts(name: &str, texts: &[&str]) -> Vec<Input> {
    texts
        .iter()
        .map(|t| Input::file(name, t.as_bytes().to_vec()))
        .collect()
}

/// TOML content seeds: entries of the engine's kinds, with references, lists, conditions,
/// and a patch.
pub fn content() -> Vec<Input> {
    texts(
        "a.toml",
        &[
            "[[region]]\nid = \"north\"\nview_distance = 250\n\n[[place]]\nid = \"camp\"\n\
             region = \"north\"\nload_distance = 200\nscenery = [{ position = [1, 0, 2.5] }]\n\
             entities = [{ id = \"start\", position = [0, 0, 0] }]\n",
            "[[condition]]\nid = \"open\"\nwhen = \"not a.b and (told(c#d) or n > 2)\"\n",
            "# A comment.\n[[language]]\nid = \"german\"\ntag = \"de\"\nname = \"Deutsch\"\n\n\
             [[text]]\nid = \"hello\"\nmessage = \"Hello, {name}!\"\n",
            "[[place]]\nid = \"camp\"\npatch = true\nload_distance = 300\n",
        ],
    )
}

/// Dialogue syntax seeds: every element, in both indentation characters.
pub fn dialogue() -> Vec<Input> {
    texts(
        "a.dlg",
        &[
            "// A comment.\ndialogue smith_talk\nvar asked = false\nvar n = 3\n\n\
             topic ask_work for smith\n  with smithy#wife as wife\n  when not asked\n  \
             menu \"Any \\\"work\\\"?\" #line:p2x8rm\n  order 5\n\n  \
             speaker: My apprentice left. #line:k3f9qa\n  \
             choice \"I'll find him.\" #line:a81bz0\n    when n > 2\n    shown\n    \
             do asked = true\n    wife: Bless you. #line:q7v2lc\n  \
             choice \"No.\" #line:h5w1tn\n    -> grumble\n  if asked\n    \
             player: Again? #line:c9e3ub\n  else\n    speaker: Well. #line:t2n8wd\n\n\
             node grumble\n  speaker: Nobody helps. #line:x4r6pd\n  -> end\n",
            "dialogue smith_more replace\ntopic news for smith\n\trepeatable\n\t\
             menu \"News?\" #line:aaaaa1\n\n\tspeaker: None today. #line:aaaaa2\n",
        ],
    )
}

/// Condition and effect seeds.
pub fn condition() -> Vec<Input> {
    texts(
        "a.txt",
        &[
            "not asked and (n > 2 or told(smith_talk#ask_work))",
            "quest_at(missing_smith#found_ring) or x.y == \"p/q-1\"",
            "-(a + 2.5) - 3 <= n",
            "asked = true",
            "n = n + 1",
            "set_step(missing_smith#ask_around)",
        ],
    )
}
