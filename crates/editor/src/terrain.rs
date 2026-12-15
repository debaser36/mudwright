//! The terrain tools' strokes (ENG-EDIT, Terrain sculpt and paint): raise, lower, smooth,
//! and flatten stroke the source heightmap, paint strokes the weight images, and cut and
//! fill stroke the hole mask. One stroke is one commit, whose history step holds the changed
//! rectangle of pixels; a stroke that needs a weight image or a hole mask the terrain lacks
//! creates it and names it in the terrain source.

use std::ops::Range;

use mudwright_core::math::Vec2;
use mudwright_terrain::{
    Brush, HeightPatch, HolePatch, Sculpt, Terrain, TerrainSource, WeightPatch, WeightPoint,
    image_file, parse_source, sculpt,
};
use mudwright_world::TERRAIN_EXTENSION;

use crate::image::{Image, ImageKind, ImageRect};
use crate::{Commit, EditError, Sources};

/// The most weight images a terrain source names (ENG-TER, Source files).
const MAX_WEIGHT_IMAGES: usize = 4;

/// The file of a terrain's source, given its logical path, such as a region's `terrain`.
pub fn terrain_file(terrain: &str) -> String {
    format!("{terrain}.{TERRAIN_EXTENSION}")
}

/// The heightmap file of the terrain source `file`, relative to the target root.
pub fn heightmap_file(sources: &Sources, file: &str) -> Result<String, EditError> {
    Ok(image_file(&read_source(sources, file)?.1.heightmap))
}

/// The hole mask file of the terrain source `file`, if it names one.
pub fn hole_mask_file(sources: &Sources, file: &str) -> Result<Option<String>, EditError> {
    Ok(read_source(sources, file)?
        .1
        .hole_mask
        .as_deref()
        .map(image_file))
}

/// The weight image files of the terrain source `file`, in its order.
pub fn weight_image_files(sources: &Sources, file: &str) -> Result<Vec<String>, EditError> {
    let source = read_source(sources, file)?.1;
    Ok(source.weight_images.iter().map(|p| image_file(p)).collect())
}

/// The weight points that the weight images of the terrain source `file` make over the
/// rectangle of `width` × `depth` points at (`x`, `z`), as the cook makes them: the preview of
/// a paint step's undo or redo once it is written. Without weight images, every point is
/// layer 0 alone.
pub fn weight_patch(
    sources: &Sources,
    file: &str,
    terrain: &Terrain,
    (x, z): (u32, u32),
    (width, depth): (u32, u32),
) -> Result<WeightPatch, EditError> {
    let source = read_source(sources, file)?.1;
    let size = (
        source.weight_resolution.points(terrain.cells_x()),
        source.weight_resolution.points(terrain.cells_z()),
    );
    let mut rects = Vec::with_capacity(source.weight_images.len());
    for path in &source.weight_images {
        let file = image_file(path);
        let image = read_image(sources, &file, size, 4, "a weight image")?;
        let rect = image
            .read(x, z, width, depth)
            .ok_or_else(|| EditError::Invalid {
                file: file.clone(),
                message: "the rectangle lies beyond the weight image".to_owned(),
            })?;
        rects.push(rect.bytes);
    }
    let points = cooked_points(&rects, width as usize * depth as usize, source.layers.len());
    Ok(WeightPatch {
        x,
        z,
        width,
        depth,
        points,
    })
}

/// The weight points the cook makes of `count` pixels of each weight image, given as the RGBA
/// bytes of the same rectangle of each, on a terrain of `layers` layers.
fn cooked_points(images: &[Vec<u8>], count: usize, layers: usize) -> Vec<WeightPoint> {
    (0..count)
        .map(|n| {
            let mut w = [0u8; 16];
            for (i, bytes) in images.iter().take(MAX_WEIGHT_IMAGES).enumerate() {
                if let Some(px) = bytes.get(n * 4..n * 4 + 4) {
                    w[4 * i..4 * i + 4].copy_from_slice(px);
                }
            }
            WeightPoint::of_layer_weights(&w, layers)
        })
        .collect()
}

/// The terrain source `file`'s text and what it says.
fn read_source(sources: &Sources, file: &str) -> Result<(String, TerrainSource), EditError> {
    let text = sources.read(file)?.ok_or_else(|| EditError::Invalid {
        file: file.to_owned(),
        message: "the terrain source doesn't exist in the target root".to_owned(),
    })?;
    let source = parse_source(file, text.as_bytes()).map_err(|errors| EditError::Invalid {
        file: file.to_owned(),
        message: errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; "),
    })?;
    Ok((text, source))
}

/// The span edit that sets a top-level key of a terrain source's text to `value`, written
/// as TOML: the key's value is replaced, or a line is added before the first table.
fn set_key(
    file: &str,
    text: &str,
    key: &str,
    value: &str,
) -> Result<Vec<(Range<usize>, String)>, EditError> {
    let doc = toml_edit::Document::parse(text).map_err(|e| EditError::Syntax {
        file: file.to_owned(),
        message: e.message().to_owned(),
    })?;
    if let Some(span) = doc
        .get(key)
        .and_then(|i| i.as_value())
        .and_then(|v| v.span())
    {
        return Ok(vec![(span, value.to_owned())]);
    }
    Ok(vec![(0..0, format!("{key} = {value}\n"))])
}

/// A TOML string.
fn quoted(text: &str) -> String {
    toml_edit::Value::from(text).to_string().trim().to_owned()
}

/// A terrain source file's logical path: its file name without the extension.
fn logical(file: &str) -> &str {
    file.strip_suffix(&format!(".{TERRAIN_EXTENSION}"))
        .unwrap_or(file)
}

/// Reads an image of the target root that must have `size` and `pixel` bytes per pixel.
fn read_image(
    sources: &Sources,
    file: &str,
    size: (u32, u32),
    pixel: usize,
    what: &str,
) -> Result<Image, EditError> {
    let bytes = std::fs::read(sources.root().join(file)).map_err(|e| EditError::Io {
        file: file.to_owned(),
        message: format!("can't read it: {e}"),
    })?;
    let image = Image::decode(file, &bytes)?;
    if image.size() != size || image.pixel_bytes() != pixel {
        return Err(EditError::Invalid {
            file: file.to_owned(),
            message: format!(
                "{what} must be {} x {} pixels of {pixel} bytes, as the loaded terrain is; \
                 stroke again once its re-cook is in",
                size.0, size.1
            ),
        });
    }
    Ok(image)
}

/// The rectangle of a grid of `size` points, spaced `step` m apart from `origin`, that lies
/// within `radius` of any point of `path`, as the first point and the count along each axis.
fn covered(
    origin: Vec2,
    step: f32,
    size: (u32, u32),
    radius: f32,
    path: &[Vec2],
) -> Option<(u32, u32, u32, u32)> {
    let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    for p in path {
        lo = lo.min((*p - origin) / step - radius / step);
        hi = hi.max((*p - origin) / step + radius / step);
    }
    let last = Vec2::new(size.0 as f32 - 1.0, size.1 as f32 - 1.0);
    let (lo, hi) = (lo.ceil().max(Vec2::ZERO), hi.floor().min(last));
    (lo.x <= hi.x && lo.y <= hi.y).then(|| {
        let (x, z) = (lo.x as u32, lo.y as u32);
        (x, z, hi.x as u32 - x + 1, hi.y as u32 - z + 1)
    })
}

/// One paint stroke of terrain layer `layer` on the terrain whose source is `file`: at each
/// weight point under the brush, the layer's weight moves toward full by the brush's strength
/// (0 to 1) and falloff at each point of `path`, and every other layer's weight shrinks by
/// the same share. A point with no weight, which is layer 0 alone, starts as layer 0 at full.
/// The weight images the layer needs are created and named in the source if it lacks them.
/// Returns the weight points the re-cook will make of the rectangle, for the preview, with the
/// commit; `None` if the stroke changes no weight.
pub fn paint_stroke(
    sources: &Sources,
    file: &str,
    terrain: &Terrain,
    layer: usize,
    brush: &Brush,
    path: &[Vec2],
) -> Result<Option<(WeightPatch, Commit)>, EditError> {
    let (text, source) = read_source(sources, file)?;
    if layer >= source.layers.len() {
        return Err(EditError::Invalid {
            file: file.to_owned(),
            message: format!(
                "the terrain has {} layers, so it has no layer {layer}",
                source.layers.len()
            ),
        });
    }
    let resolution = source.weight_resolution;
    let size = (
        resolution.points(terrain.cells_x()),
        resolution.points(terrain.cells_z()),
    );
    let step = resolution.divisor() as f32 * terrain.spacing;
    let origin = Vec2::from(terrain.origin);
    let Some((x, z, width, depth)) = covered(origin, step, size, brush.radius, path) else {
        return Ok(None);
    };
    let needed = layer / 4 + 1;
    let count = source
        .weight_images
        .len()
        .max(needed)
        .min(MAX_WEIGHT_IMAGES);
    let mut paths = source.weight_images.clone();
    let mut images = Vec::with_capacity(count);
    for i in 0..count {
        if let Some(path) = source.weight_images.get(i) {
            let file = image_file(path);
            let image = read_image(sources, &file, size, 4, "a weight image")?;
            images.push((file, image, false));
        } else {
            let path = format!("{}_weights{i}", logical(file));
            images.push((
                image_file(&path),
                Image::blank(size.0, size.1, ImageKind::Rgba8),
                true,
            ));
            paths.push(path);
        }
    }
    // Every layer's weights over the rectangle, point by point.
    let points = width as usize * depth as usize;
    let layers = count * 4;
    let mut weights = vec![0.0f32; points * layers];
    for (i, (_, image, _)) in images.iter().enumerate() {
        let Some(rect) = image.read(x, z, width, depth) else {
            return Ok(None);
        };
        for (n, px) in rect.bytes.as_chunks::<4>().0.iter().enumerate() {
            for (k, &w) in px.iter().enumerate() {
                weights[n * layers + i * 4 + k] = f32::from(w);
            }
        }
    }
    let strength = brush.strength.clamp(0.0, 1.0);
    for center in path {
        for n in 0..points {
            let (px, pz) = (x + (n as u32) % width, z + (n as u32) / width);
            let at = origin + Vec2::new(px as f32, pz as f32) * step;
            let e = strength * brush.falloff.at(at.distance(*center) / brush.radius);
            if at.distance(*center) > brush.radius || e <= 0.0 {
                continue;
            }
            let w = &mut weights[n * layers..(n + 1) * layers];
            if w.iter().all(|&v| v == 0.0) {
                w[0] = 255.0;
            }
            for (l, v) in w.iter_mut().enumerate() {
                *v = if l == layer {
                    *v + (255.0 - *v) * e
                } else {
                    *v * (1.0 - e)
                };
            }
        }
    }
    let mut commit = Commit::new("paint terrain");
    let mut changed = false;
    let mut written = Vec::with_capacity(images.len());
    for (i, (image_file, image, created)) in images.iter().enumerate() {
        let bytes: Vec<u8> = (0..points)
            .flat_map(|n| (0..4).map(move |k| (n, k)))
            .map(|(n, k)| weights[n * layers + i * 4 + k].round().clamp(0.0, 255.0) as u8)
            .collect();
        let rect = ImageRect {
            x,
            y: z,
            width,
            height: depth,
            bytes,
        };
        if *created {
            commit = commit.create_image(image_file, size.0, size.1, ImageKind::Rgba8);
        }
        changed |= image.read(x, z, width, depth).as_ref() != Some(&rect);
        written.push(rect.bytes.clone());
        commit = commit.image(image_file, rect);
    }
    if !changed {
        return Ok(None);
    }
    let patch = WeightPatch {
        x,
        z,
        width,
        depth,
        points: cooked_points(&written, points, source.layers.len()),
    };
    if paths.len() > source.weight_images.len() {
        let list: Vec<String> = paths.iter().map(|p| quoted(p)).collect();
        let edits = set_key(
            file,
            &text,
            "weight_images",
            &format!("[{}]", list.join(", ")),
        )?;
        commit = commit.replace(file, &text, edits);
    }
    Ok(Some((patch, commit)))
}

/// One hole stroke on the terrain whose source is `file`: every cell whose center lies under
/// the brush becomes a hole (`cut`) or ground again. A cut on a terrain without a hole mask
/// creates one, of the heightmap's size, and names it in the source. Returns the changed
/// cells, for the preview, with the commit; `None` if the stroke changes no cell.
pub fn hole_stroke(
    sources: &Sources,
    file: &str,
    terrain: &Terrain,
    cut: bool,
    brush: &Brush,
    path: &[Vec2],
) -> Result<Option<(HolePatch, Commit)>, EditError> {
    let (text, source) = read_source(sources, file)?;
    let size = (terrain.width, terrain.depth);
    let (mask_file, mask, created) = match &source.hole_mask {
        Some(path) => {
            let mask_file = image_file(path);
            let mask = read_image(sources, &mask_file, size, 1, "the hole mask")?;
            (mask_file, mask, None)
        }
        None if !cut => return Ok(None),
        None => {
            let path = format!("{}_holes", logical(file));
            let blank = Image::blank(size.0, size.1, ImageKind::Gray8);
            (image_file(&path), blank, Some(path))
        }
    };
    // Cells, whose centers are half a cell in from their first sample.
    let cells = (terrain.cells_x(), terrain.cells_z());
    let origin = Vec2::from(terrain.origin) + Vec2::splat(terrain.spacing * 0.5);
    let Some((x, z, width, depth)) = covered(origin, terrain.spacing, cells, brush.radius, path)
    else {
        return Ok(None);
    };
    let Some(before) = mask.read(x, z, width, depth) else {
        return Ok(None);
    };
    let mut holes = Vec::with_capacity(before.bytes.len());
    let mut bytes = before.bytes.clone();
    for (n, value) in bytes.iter_mut().enumerate() {
        let (cx, cz) = (x + n as u32 % width, z + n as u32 / width);
        let center = origin + Vec2::new(cx as f32, cz as f32) * terrain.spacing;
        if path.iter().any(|p| center.distance(*p) <= brush.radius) {
            *value = if cut { 255 } else { 0 };
        }
        holes.push(*value != 0);
    }
    if bytes == before.bytes {
        return Ok(None);
    }
    let rect = ImageRect {
        x,
        y: z,
        width,
        height: depth,
        bytes,
    };
    let label = if cut {
        "cut terrain holes"
    } else {
        "fill terrain holes"
    };
    let mut commit = Commit::new(label);
    if let Some(path) = created {
        commit = commit.create_image(&mask_file, size.0, size.1, ImageKind::Gray8);
        let edits = set_key(file, &text, "hole_mask", &quoted(&path))?;
        commit = commit.replace(file, &text, edits);
    }
    commit = commit.image(&mask_file, rect);
    let patch = HolePatch {
        x,
        z,
        width,
        depth,
        holes,
    };
    Ok(Some((patch, commit)))
}

/// A heightmap's samples as stored, row by row, with its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heightmap {
    /// Samples along X.
    pub width: u32,
    /// Samples along Z.
    pub depth: u32,
    /// The samples, row by row.
    pub heights: Vec<u16>,
}

impl Heightmap {
    /// Reads the 16-bit grayscale heightmap `file` as it is on disk now.
    pub fn read(sources: &Sources, file: &str) -> Result<Self, EditError> {
        let bytes = std::fs::read(sources.root().join(file)).map_err(|e| EditError::Io {
            file: file.to_owned(),
            message: format!("can't read it: {e}"),
        })?;
        let image = Image::decode(file, &bytes)?;
        if image.pixel_bytes() != 2 {
            return Err(EditError::Invalid {
                file: file.to_owned(),
                message: "a heightmap is a 16-bit grayscale PNG".to_owned(),
            });
        }
        let (width, depth) = image.size();
        let heights = image
            .data()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&s| u16::from_be_bytes(s))
            .collect();
        Ok(Self {
            width,
            depth,
            heights,
        })
    }
}

/// A heightmap rectangle as the image rectangle a commit writes.
pub fn height_rect(patch: &HeightPatch) -> ImageRect {
    ImageRect {
        x: patch.x,
        y: patch.z,
        width: patch.width,
        height: patch.depth,
        bytes: patch.heights.iter().flat_map(|h| h.to_be_bytes()).collect(),
    }
}

/// An image rectangle of a heightmap as the patch it holds.
pub fn height_patch(rect: &ImageRect) -> HeightPatch {
    HeightPatch {
        x: rect.x,
        z: rect.y,
        width: rect.width,
        depth: rect.height,
        heights: rect
            .bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&s| u16::from_be_bytes(s))
            .collect(),
    }
}

/// One sculpting stroke of `tool` on the terrain whose source is `file`: reads its heightmap
/// as it is on disk now and strokes it along `path` over `terrain`, the loaded version.
/// Returns the changed rectangle, for the preview, with the commit that writes it; `None` if
/// the stroke changes no height. Refused if the heightmap's size isn't the loaded terrain's.
pub fn sculpt_stroke(
    sources: &Sources,
    file: &str,
    terrain: &Terrain,
    tool: Sculpt,
    brush: &Brush,
    path: &[Vec2],
) -> Result<Option<(HeightPatch, Commit)>, EditError> {
    let heightmap_file = heightmap_file(sources, file)?;
    let map = Heightmap::read(sources, &heightmap_file)?;
    if (map.width, map.depth) != (terrain.width, terrain.depth) {
        return Err(EditError::Invalid {
            file: heightmap_file,
            message: format!(
                "the heightmap has {} x {} samples and the loaded terrain {} x {}; stroke \
                 again once its re-cook is in",
                map.width, map.depth, terrain.width, terrain.depth
            ),
        });
    }
    let Some(patch) = sculpt(terrain, &map.heights, tool, brush, path) else {
        return Ok(None);
    };
    let label = match tool {
        Sculpt::Raise => "raise terrain",
        Sculpt::Lower => "lower terrain",
        Sculpt::Smooth => "smooth terrain",
        Sculpt::Flatten(_) => "flatten terrain",
    };
    let commit = Commit::new(label).image(&heightmap_file, height_rect(&patch));
    Ok(Some((patch, commit)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use mudwright_terrain::Falloff;
    use mudwright_terrain::testkit::{Files, gray16, layer, rgba8, shaped};

    use super::*;

    /// The test terrain: 33 samples per side at 1 m, centered on the origin, flat at 0 m in
    /// a height range of ±100 m, as its source and heightmap in `root` say.
    fn files(root: &Path) -> (Terrain, u16) {
        files_with(root, "", 1)
    }

    /// The same, with `top` added to the source's top-level fields and `layers` layers.
    fn files_with(root: &Path, top: &str, layers: usize) -> (Terrain, u16) {
        let flat = (100.0f32 / 200.0 * 65535.0).round() as u16;
        std::fs::create_dir_all(root.join("terrain")).unwrap();
        std::fs::create_dir_all(root.join("t")).unwrap();
        let tables: String = (0..layers).map(|n| layer(n, "")).collect();
        let source = format!(
            "# The vale.\nheightmap = \"t/height\"\nheight_range = [-100.0, 100.0]\n{top}\n{tables}"
        );
        std::fs::write(root.join("terrain/vale.terrain"), source).unwrap();
        std::fs::write(root.join("t/height.png"), gray16(33, 33, |_, _| flat)).unwrap();
        (shaped(33, 1.0, |_, _| 0.0), flat)
    }

    fn raise() -> Brush {
        Brush {
            radius: 4.0,
            strength: 2.0,
            falloff: Falloff::Smooth,
        }
    }

    fn tmp() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mudwright-editor-terrain-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // req: ENG-EDIT-024
    #[test]
    fn a_raise_stroke_writes_its_preview_into_the_heightmap_in_one_commit_that_undo_reverts() {
        let root = tmp();
        let (terrain, flat) = files(&root);
        let mut sources = Sources::new(&root);
        let file = terrain_file("terrain/vale");
        assert_eq!(heightmap_file(&sources, &file).unwrap(), "t/height.png");
        let (patch, commit) = sculpt_stroke(
            &sources,
            &file,
            &terrain,
            Sculpt::Raise,
            &raise(),
            &[Vec2::ZERO],
        )
        .unwrap()
        .unwrap();
        assert!(sources.commit(&commit).unwrap().is_empty());

        // The heightmap holds the preview's heights, and every other sample as it was.
        let map = Heightmap::read(&sources, "t/height.png").unwrap();
        let mut expected = vec![flat; 33 * 33];
        patch.apply(&mut expected, 33);
        assert_eq!(map.heights, expected);
        let center = terrain.height_of(map.heights[16 * 33 + 16]);
        assert!((center - 2.0).abs() < 0.01, "{center}");

        // One step, holding only the brush's rectangle.
        assert_eq!(sources.undo_len(), 1);
        let step = sources.next_undo().unwrap();
        assert_eq!(step.label, "raise terrain");
        assert_eq!(step.images.len(), 1);
        let rect = &step.images[0].after;
        assert_eq!(height_patch(rect), patch);
        assert!(rect.width < 33 && rect.height < 33);
        assert!(step.images[0].before.bytes.len() < 33 * 33 * 2 / 4);

        sources.undo().unwrap();
        let undone = Heightmap::read(&sources, "t/height.png").unwrap();
        assert!(undone.heights.iter().all(|&h| h == flat));
        sources.redo().unwrap();
        assert_eq!(
            Heightmap::read(&sources, "t/height.png").unwrap().heights,
            expected
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    // req: ENG-EDIT-024
    #[test]
    fn a_stroke_whose_rectangle_was_changed_by_hand_is_not_undone() {
        let root = tmp();
        let (terrain, flat) = files(&root);
        let mut sources = Sources::new(&root);
        let file = terrain_file("terrain/vale");
        let (_, commit) = sculpt_stroke(
            &sources,
            &file,
            &terrain,
            Sculpt::Raise,
            &raise(),
            &[Vec2::ZERO],
        )
        .unwrap()
        .unwrap();
        sources.commit(&commit).unwrap();
        let png = gray16(33, 33, |_, _| flat + 1);
        std::fs::write(root.join("t/height.png"), &png).unwrap();
        assert_eq!(
            sources.undo(),
            Err(EditError::Changed {
                file: "t/height.png".to_owned()
            })
        );
        assert_eq!(std::fs::read(root.join("t/height.png")).unwrap(), png);

        // A heightmap of another size than the loaded terrain's is refused.
        std::fs::write(root.join("t/height.png"), gray16(17, 17, |_, _| flat)).unwrap();
        let refused = sculpt_stroke(
            &sources,
            &file,
            &terrain,
            Sculpt::Raise,
            &raise(),
            &[Vec2::ZERO],
        );
        assert!(matches!(refused, Err(EditError::Invalid { .. })));
        // A stroke off the terrain changes nothing.
        std::fs::write(root.join("t/height.png"), gray16(33, 33, |_, _| flat)).unwrap();
        let off = [Vec2::new(500.0, 500.0)];
        let none = sculpt_stroke(&sources, &file, &terrain, Sculpt::Raise, &raise(), &off);
        assert_eq!(none, Ok(None));
        std::fs::remove_dir_all(root).unwrap();
    }

    const SOURCE: &str = "terrain/vale.terrain";

    /// The terrain cooked from the source files in `root` as they are now.
    fn recook(root: &Path) -> Terrain {
        let text = std::fs::read_to_string(root.join(SOURCE)).unwrap();
        let source = parse_source(SOURCE, text.as_bytes()).unwrap();
        let mut files = Files::default();
        let images = [Some(source.heightmap.clone()), source.hole_mask.clone()];
        for path in images.into_iter().flatten().chain(source.weight_images) {
            files.png(&path, std::fs::read(root.join(image_file(&path))).unwrap());
        }
        files.cook(&text).unwrap().terrain
    }

    fn paint() -> Brush {
        Brush {
            radius: 4.0,
            strength: 1.0,
            falloff: Falloff::Constant,
        }
    }

    // req: ENG-EDIT-036, ENG-EDIT-037
    #[test]
    fn a_paint_stroke_of_a_layer_no_weight_image_holds_adds_one_and_one_undo_restores_both() {
        let root = tmp();
        let (terrain, _) = files_with(&root, "", 3);
        let original = std::fs::read_to_string(root.join(SOURCE)).unwrap();
        assert_eq!(recook(&root).strongest_layer_at(0.0, 0.0), Some(0));
        let mut sources = Sources::new(&root);
        let (patch, commit) = paint_stroke(&sources, SOURCE, &terrain, 2, &paint(), &[Vec2::ZERO])
            .unwrap()
            .unwrap();
        // The preview's points at the center are layer 2's, and the re-cook's are the preview's.
        let center = patch.get(8, 8).unwrap();
        assert_eq!((center.layers()[0], center.raw_weights()[0]), (2, 255));
        assert!(
            !sources.commit(&commit).unwrap().is_empty(),
            "the source reloads"
        );

        // The source names the new weight image, and nothing else of it changed.
        let text = std::fs::read_to_string(root.join(SOURCE)).unwrap();
        assert_eq!(
            text,
            format!("weight_images = [\"terrain/vale_weights0\"]\n{original}")
        );
        assert!(root.join("terrain/vale_weights0.png").exists());
        // After the re-cook, layer 2 is the strongest at the stroke's center, and layer 0
        // still away from it.
        let cooked = recook(&root);
        assert!(patch.matches(&cooked));
        assert_eq!(cooked.strongest_layer_at(0.0, 0.0), Some(2));
        assert_eq!(cooked.strongest_layer_at(12.0, 12.0), Some(0));
        // One step, whose image part holds only the brush's rectangle of weight points.
        let step = sources.next_undo().unwrap();
        assert_eq!(step.label, "paint terrain");
        assert_eq!(step.created.len(), 1);
        assert!(step.images[0].after.width < 17 && step.images[0].after.height < 17);

        // One undo restores both files: the image goes, and the source is as it was.
        sources.undo().unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(SOURCE)).unwrap(),
            original
        );
        assert!(!root.join("terrain/vale_weights0.png").exists());
        // The undo's preview, read back from the images, is what its re-cook makes.
        let rect = ((patch.x, patch.z), (patch.width, patch.depth));
        let undone = weight_patch(&sources, SOURCE, &terrain, rect.0, rect.1).unwrap();
        assert!(undone.matches(&recook(&root)) && !patch.matches(&recook(&root)));
        sources.redo().unwrap();
        assert_eq!(
            weight_image_files(&sources, SOURCE).unwrap(),
            ["terrain/vale_weights0.png"]
        );
        let redone = weight_patch(&sources, SOURCE, &terrain, rect.0, rect.1).unwrap();
        assert_eq!(redone, patch);
        assert_eq!(recook(&root).strongest_layer_at(0.0, 0.0), Some(2));
        std::fs::remove_dir_all(root).unwrap();
    }

    // req: ENG-EDIT-036
    #[test]
    fn painting_a_layer_of_a_later_weight_image_extends_the_list_and_keeps_the_first() {
        let root = tmp();
        let (terrain, _) = files_with(&root, "weight_images = [\"t/w0\"] # painted by hand", 6);
        // The first image paints layer 1 everywhere.
        let w0 = rgba8(17, 17, |_, _| [0, 255, 0, 0]);
        std::fs::write(root.join("t/w0.png"), &w0).unwrap();
        assert_eq!(recook(&root).strongest_layer_at(0.0, 0.0), Some(1));
        let mut sources = Sources::new(&root);
        let (patch, commit) = paint_stroke(&sources, SOURCE, &terrain, 5, &paint(), &[Vec2::ZERO])
            .unwrap()
            .unwrap();
        sources.commit(&commit).unwrap();
        let text = std::fs::read_to_string(root.join(SOURCE)).unwrap();
        assert!(
            text.contains(
                "weight_images = [\"t/w0\", \"terrain/vale_weights1\"] # painted by hand"
            ),
            "{text}"
        );
        let cooked = recook(&root);
        assert!(patch.matches(&cooked));
        assert_eq!(cooked.strongest_layer_at(0.0, 0.0), Some(5));
        assert_eq!(cooked.strongest_layer_at(12.0, 12.0), Some(1));
        // A layer the terrain doesn't have is refused.
        let refused = paint_stroke(&sources, SOURCE, &terrain, 6, &paint(), &[Vec2::ZERO]);
        assert!(matches!(refused, Err(EditError::Invalid { .. })));
        std::fs::remove_dir_all(root).unwrap();
    }

    // req: ENG-EDIT-036
    #[test]
    fn a_hole_stroke_on_a_terrain_without_a_mask_creates_one_that_one_undo_removes() {
        let root = tmp();
        let (terrain, _) = files(&root);
        let original = std::fs::read_to_string(root.join(SOURCE)).unwrap();
        let mut sources = Sources::new(&root);
        let brush = Brush {
            radius: 1.5,
            strength: 1.0,
            falloff: Falloff::Constant,
        };
        // Filling on a terrain without holes changes nothing.
        let fill = hole_stroke(&sources, SOURCE, &terrain, false, &brush, &[Vec2::ZERO]);
        assert_eq!(fill, Ok(None));
        let (patch, commit) = hole_stroke(&sources, SOURCE, &terrain, true, &brush, &[Vec2::ZERO])
            .unwrap()
            .unwrap();
        // The cells around the origin are holes: cell 16 spans 0 to 1 m.
        assert_eq!(patch.get(15, 15), Some(true));
        assert_eq!(patch.get(16, 16), Some(true));
        sources.commit(&commit).unwrap();
        assert_eq!(
            hole_mask_file(&sources, SOURCE).unwrap().as_deref(),
            Some("terrain/vale_holes.png")
        );
        let text = std::fs::read_to_string(root.join(SOURCE)).unwrap();
        assert_eq!(
            text,
            format!("hole_mask = \"terrain/vale_holes\"\n{original}")
        );
        let cooked = recook(&root);
        assert!(cooked.is_hole(16, 16) && cooked.is_hole(15, 15));
        assert!(!cooked.is_hole(10, 10));
        assert!(patch.matches(&cooked));
        // The step's image part holds only the brush's rectangle of the 32 by 32 cells.
        let step = sources.next_undo().unwrap();
        assert_eq!(step.created.len(), 1);
        assert!(step.images[0].after.width < 8 && step.images[0].after.height < 8);

        // Filling them again keeps the mask; undoing both removes it and its line.
        let (_, commit) = hole_stroke(&sources, SOURCE, &terrain, false, &brush, &[Vec2::ZERO])
            .unwrap()
            .unwrap();
        sources.commit(&commit).unwrap();
        assert!(!recook(&root).is_hole(16, 16));
        let step = sources.next_undo().unwrap();
        assert!(step.created.is_empty());
        assert!(step.images[0].after.width < 8 && step.images[0].after.height < 8);
        sources.undo().unwrap();
        sources.undo().unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(SOURCE)).unwrap(),
            original
        );
        assert!(!root.join("terrain/vale_holes.png").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
