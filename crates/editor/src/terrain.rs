//! The terrain tools' strokes (ENG-EDIT, Terrain sculpt and paint): raise, lower, smooth,
//! and flatten stroke the source heightmap, and one stroke is one commit, whose history step
//! holds the changed rectangle of samples.

use mudwright_core::math::Vec2;
use mudwright_terrain::{Brush, HeightPatch, Sculpt, Terrain, image_file, parse_source, sculpt};

use mudwright_world::TERRAIN_EXTENSION;

use crate::image::{Image, ImageRect};
use crate::{Commit, EditError, Sources};

/// The file of a terrain's source, given its logical path, such as a region's `terrain`.
pub fn terrain_file(terrain: &str) -> String {
    format!("{terrain}.{TERRAIN_EXTENSION}")
}

/// The heightmap file of the terrain source `file`, relative to the target root.
pub fn heightmap_file(sources: &Sources, file: &str) -> Result<String, EditError> {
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
    Ok(image_file(&source.heightmap))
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
    use mudwright_terrain::testkit::{gray16, layer, shaped};

    use super::*;

    /// The test terrain: 33 samples per side at 1 m, centered on the origin, flat at 0 m in
    /// a height range of ±100 m, as its source and heightmap in `root` say.
    fn files(root: &Path) -> (Terrain, u16) {
        let flat = (100.0f32 / 200.0 * 65535.0).round() as u16;
        std::fs::create_dir_all(root.join("terrain")).unwrap();
        std::fs::create_dir_all(root.join("t")).unwrap();
        let source = format!(
            "heightmap = \"t/height\"\nheight_range = [-100.0, 100.0]\n{}",
            layer(0, "")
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
}
