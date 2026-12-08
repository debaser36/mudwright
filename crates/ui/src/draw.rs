//! The toolkit's draw list (ENG-UI, Toolkit model): textured and colored quads in draw order,
//! which a higher layer converts into render's 2D draw list.

use crate::rect::Rect;

/// What a quad samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrawTexture {
    /// Nothing: the color alone.
    None,
    /// A glyph atlas page: one byte of coverage per texel, which multiplies the color.
    GlyphPage(u32),
    /// An image of the theme in use, by its index in [`crate::Theme::images`]; its texels,
    /// premultiplied, multiply the color.
    Image(u32),
}

/// A rectangle drawn in one color, optionally sampling a texture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    /// Where it is drawn, in physical pixels from the window's top-left corner, +y down.
    pub rect: Rect,
    /// The part of the texture it shows, 0 to 1 across the texture.
    pub uv: Rect,
    /// The texture it samples.
    pub texture: DrawTexture,
    /// Premultiplied RGBA in sRGB encoding.
    pub color: [u8; 4],
}

/// One frame's drawing of every screen, bottom screen first; later quads cover earlier ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrawList {
    /// The quads in draw order.
    pub quads: Vec<Quad>,
}
