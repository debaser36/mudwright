//! 2D draw lists (ENG-REN, Render API, Boundaries): triangles with vertex colors over the
//! output, clipped by rectangles, sampling the textures they name. The UI toolkit's draw list,
//! egui's meshes, and debug overlays are converted into them by a higher layer; the 2D pass
//! draws them at the output size, after the 3D image is upscaled (ENG-REN-067).
//!
//! Positions are in physical pixels of the output, from its top-left corner, with y down.
//! Colors are premultiplied RGBA in sRGB encoding, as egui's are, and blend in that encoding.

use std::ops::Range;

use mudwright_core::Handle;
use mudwright_core::math::Vec2;

use crate::residency::TextureHandle;

pub(crate) mod pass;

/// Kind marker of [`Image2dHandle`].
pub enum Image2dKind {}
/// A 2D image that its owner creates and updates in place, such as a glyph atlas page.
pub type Image2dHandle = Handle<Image2dKind>;

/// What a 2D image's texels hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Image2dFormat {
    /// One byte per texel: coverage, which multiplies the vertex color, as in glyph atlas
    /// pages.
    Coverage,
    /// Four bytes per texel: premultiplied RGBA in sRGB encoding, which multiplies the vertex
    /// color, as in egui's textures.
    Rgba,
}

impl Image2dFormat {
    /// Bytes per texel.
    pub fn texel_bytes(self) -> u32 {
        match self {
            Self::Coverage => 1,
            Self::Rgba => 4,
        }
    }
}

/// What a 2D draw samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Texture2d {
    /// Nothing: the vertex colors alone.
    None,
    /// A 2D image; a removed one draws nothing.
    Image(Image2dHandle),
    /// A texture asset of sRGB color with straight alpha, such as a UI image; one that isn't
    /// uploaded draws the checkerboard placeholder (ENG-REN-033).
    Texture(TextureHandle),
    /// The preview view of this index among the frame's, as [`crate::Scene::request_preview`]
    /// returned it: premultiplied and sRGB-encoded, transparent where it shows nothing. One
    /// that the frame didn't request draws nothing.
    Preview(usize),
}

/// A rectangle in output pixels, or in texture coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect2d {
    /// The top-left corner.
    pub min: Vec2,
    /// The bottom-right corner.
    pub max: Vec2,
}

impl Rect2d {
    /// The whole of a texture, in texture coordinates.
    pub const UNIT: Self = Self {
        min: Vec2::ZERO,
        max: Vec2::ONE,
    };

    /// The rectangle from `min` to `max`.
    pub fn new(min: Vec2, max: Vec2) -> Self {
        Self { min, max }
    }
}

/// A vertex of a 2D draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex2d {
    /// The position in output pixels.
    pub position: Vec2,
    /// The texture coordinates, 0 to 1 across the texture.
    pub uv: Vec2,
    /// Premultiplied RGBA in sRGB encoding.
    pub color: [u8; 4],
}

/// Bytes of one vertex in the 2D pass's vertex buffer.
pub(crate) const VERTEX_BYTES: usize = 20;

impl Vertex2d {
    /// The vertex as the 2D pass's vertex buffer holds it.
    pub(crate) fn bytes(&self) -> [u8; VERTEX_BYTES] {
        let mut out = [0; VERTEX_BYTES];
        let floats = [self.position.x, self.position.y, self.uv.x, self.uv.y];
        for (chunk, f) in out.as_chunks_mut::<4>().0.iter_mut().zip(floats) {
            *chunk = f.to_le_bytes();
        }
        out[16..].copy_from_slice(&self.color);
        out
    }
}

/// A run of a list's indices drawn with one texture and one clip rectangle.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Batch2d {
    pub(crate) texture: Texture2d,
    pub(crate) clip: Option<Rect2d>,
    pub(crate) indices: Range<u32>,
}

/// One frame's 2D drawing, in draw order; later draws cover earlier ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawList2d {
    vertices: Vec<Vertex2d>,
    indices: Vec<u32>,
    batches: Vec<Batch2d>,
    clip: Option<Rect2d>,
}

impl DrawList2d {
    /// An empty list, clipped to the output.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clips the draws added from now on to `clip`, in output pixels rounded to whole pixels;
    /// `None` clips them to the output.
    pub fn set_clip(&mut self, clip: Option<Rect2d>) {
        self.clip = clip;
    }

    /// Adds a quad covering `rect` in one color, with `uv` stretched across it.
    pub fn quad(&mut self, rect: Rect2d, uv: Rect2d, color: [u8; 4], texture: Texture2d) {
        let corner = |x: bool, y: bool| Vertex2d {
            position: Vec2::new(
                if x { rect.max.x } else { rect.min.x },
                if y { rect.max.y } else { rect.min.y },
            ),
            uv: Vec2::new(
                if x { uv.max.x } else { uv.min.x },
                if y { uv.max.y } else { uv.min.y },
            ),
            color,
        };
        let vertices = [
            corner(false, false),
            corner(true, false),
            corner(true, true),
            corner(false, true),
        ];
        self.push(texture, &vertices, &[0, 1, 2, 0, 2, 3]);
    }

    /// Adds triangles, three `indices` into `vertices` each, such as an egui mesh. Adds
    /// nothing and returns false when an index is out of range or the indices don't make
    /// whole triangles.
    pub fn mesh(&mut self, vertices: &[Vertex2d], indices: &[u32], texture: Texture2d) -> bool {
        let in_range = indices.iter().all(|&i| (i as usize) < vertices.len());
        if !in_range || !indices.len().is_multiple_of(3) {
            return false;
        }
        self.push(texture, vertices, indices);
        true
    }

    /// Whether the list draws nothing.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Its vertices, in the order they were added.
    pub fn vertices(&self) -> &[Vertex2d] {
        &self.vertices
    }

    /// Its indices into [`DrawList2d::vertices`], three per triangle.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    pub(crate) fn batches(&self) -> &[Batch2d] {
        &self.batches
    }

    /// Appends triangles, continuing the last batch when its texture and clip match.
    fn push(&mut self, texture: Texture2d, vertices: &[Vertex2d], indices: &[u32]) {
        if indices.is_empty() {
            return;
        }
        let base = self.vertices.len() as u32;
        let start = self.indices.len() as u32;
        self.vertices.extend_from_slice(vertices);
        self.indices.extend(indices.iter().map(|i| i + base));
        let end = self.indices.len() as u32;
        match self.batches.last_mut() {
            Some(b) if b.texture == texture && b.clip == self.clip && b.indices.end == start => {
                b.indices.end = end;
            }
            _ => self.batches.push(Batch2d {
                texture,
                clip: self.clip,
                indices: start..end,
            }),
        }
    }
}

/// The scissor rectangle of `clip` in an output of `size`, as x, y, width, and height; `None`
/// when nothing of it is inside the output.
pub(crate) fn scissor(clip: Option<Rect2d>, size: (u32, u32)) -> Option<[u32; 4]> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let clip = clip.unwrap_or(Rect2d::new(Vec2::ZERO, Vec2::new(w, h)));
    let x0 = clip.min.x.round().clamp(0.0, w);
    let y0 = clip.min.y.round().clamp(0.0, h);
    let x1 = clip.max.x.round().clamp(0.0, w);
    let y1 = clip.max.y.round().clamp(0.0, h);
    // Compared this way round, a NaN corner clips everything.
    (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

#[cfg(test)]
mod tests;
