//! Image sources edited by rectangles of pixels (ENG-EDIT, Terrain sculpt and paint): a PNG
//! is decoded to its samples as stored, a rectangle of them replaced, and the image encoded
//! again with the same color type and bit depth.

use std::io::Cursor;

use crate::EditError;

/// The most bytes a decoded image may hold: an 8,001-sample heightmap at 16 bits with room
/// to spare (ENG-TER, Source files).
const DECODE_LIMIT: usize = 1 << 30;

/// A rectangle of an image's pixels, in the image's own layout: row by row, each pixel's
/// samples as the PNG stores them, 16-bit samples big-endian.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRect {
    /// The first pixel's column.
    pub x: u32,
    /// The first pixel's row.
    pub y: u32,
    /// The pixels along a row.
    pub width: u32,
    /// The rows.
    pub height: u32,
    /// The pixels' bytes.
    pub bytes: Vec<u8>,
}

/// The pixel formats of the images the editor creates (ENG-TER, Source files).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    /// 8-bit grayscale, such as a hole mask.
    Gray8,
    /// 16-bit grayscale, such as a heightmap.
    Gray16,
    /// RGBA with 8 bits per channel, such as a weight image.
    Rgba8,
}

/// A decoded PNG: its samples as stored, with what it takes to encode it again.
pub(crate) struct Image {
    width: u32,
    height: u32,
    color: png::ColorType,
    depth: png::BitDepth,
    /// Bytes per pixel.
    pixel: usize,
    data: Vec<u8>,
}

impl Image {
    /// Decodes `bytes`, the content of `file`. Images with a palette or with fewer than 8
    /// bits per sample are refused: no terrain source image has them.
    pub fn decode(file: &str, bytes: &[u8]) -> Result<Self, EditError> {
        let invalid = |message: String| EditError::Invalid {
            file: file.to_owned(),
            message,
        };
        let mut decoder = png::Decoder::new_with_limits(
            Cursor::new(bytes),
            png::Limits {
                bytes: DECODE_LIMIT,
            },
        );
        decoder.set_transformations(png::Transformations::IDENTITY);
        let mut reader = decoder
            .read_info()
            .map_err(|e| invalid(format!("isn't a PNG: {e}")))?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| invalid("is too large to edit".to_owned()))?;
        let mut data = vec![0; size];
        let info = reader
            .next_frame(&mut data)
            .map_err(|e| invalid(format!("can't be decoded: {e}")))?;
        if info.color_type == png::ColorType::Indexed {
            return Err(invalid(
                "has a palette, which the editor doesn't edit".to_owned(),
            ));
        }
        let bytes_per_sample = match info.bit_depth {
            png::BitDepth::Eight => 1,
            png::BitDepth::Sixteen => 2,
            _ => {
                return Err(invalid(
                    "has fewer than 8 bits per sample, which the editor doesn't edit".to_owned(),
                ));
            }
        };
        let pixel = info.color_type.samples() * bytes_per_sample;
        data.truncate(info.line_size * info.height as usize);
        if info.line_size != info.width as usize * pixel {
            return Err(invalid("has rows of an unexpected length".to_owned()));
        }
        Ok(Self {
            width: info.width,
            height: info.height,
            color: info.color_type,
            depth: info.bit_depth,
            pixel,
            data,
        })
    }

    /// An image of `kind` with every sample zero.
    pub fn blank(width: u32, height: u32, kind: ImageKind) -> Self {
        let (color, depth, pixel) = match kind {
            ImageKind::Gray8 => (png::ColorType::Grayscale, png::BitDepth::Eight, 1),
            ImageKind::Gray16 => (png::ColorType::Grayscale, png::BitDepth::Sixteen, 2),
            ImageKind::Rgba8 => (png::ColorType::Rgba, png::BitDepth::Eight, 4),
        };
        Self {
            width,
            height,
            color,
            depth,
            pixel,
            data: vec![0; width as usize * height as usize * pixel],
        }
    }

    /// Its size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Bytes per pixel.
    pub fn pixel_bytes(&self) -> usize {
        self.pixel
    }

    /// Its samples, row by row, as stored.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The byte range of row `y`'s pixels from column `x`, `width` of them, if inside.
    fn row(&self, x: u32, y: u32, width: u32) -> Option<std::ops::Range<usize>> {
        (x.checked_add(width)? <= self.width && y < self.height).then(|| {
            let start = (y as usize * self.width as usize + x as usize) * self.pixel;
            start..start + width as usize * self.pixel
        })
    }

    /// The pixels of a rectangle, `None` if it isn't inside the image.
    pub fn read(&self, x: u32, y: u32, width: u32, height: u32) -> Option<ImageRect> {
        if y.checked_add(height)? > self.height {
            return None;
        }
        let mut bytes = Vec::with_capacity(width as usize * height as usize * self.pixel);
        for r in y..y + height {
            bytes.extend_from_slice(self.data.get(self.row(x, r, width)?)?);
        }
        Some(ImageRect {
            x,
            y,
            width,
            height,
            bytes,
        })
    }

    /// Writes a rectangle's pixels. False, with nothing written, if it isn't inside the image
    /// or its bytes don't fit its size.
    pub fn write(&mut self, rect: &ImageRect) -> bool {
        let row_bytes = rect.width as usize * self.pixel;
        let fits = rect.bytes.len() == row_bytes * rect.height as usize
            && rect
                .y
                .checked_add(rect.height)
                .is_some_and(|end| end <= self.height)
            && self.row(rect.x, rect.y, rect.width).is_some();
        if !fits {
            return false;
        }
        for (r, row) in rect.bytes.chunks(row_bytes.max(1)).enumerate() {
            if let Some(range) = self.row(rect.x, rect.y + r as u32, rect.width) {
                self.data[range].copy_from_slice(row);
            }
        }
        true
    }

    /// The image encoded as a PNG with its color type and bit depth.
    pub fn encode(&self, file: &str) -> Result<Vec<u8>, EditError> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(self.color);
        encoder.set_depth(self.depth);
        let written = encoder.write_header().and_then(|mut writer| {
            writer.write_image_data(&self.data)?;
            writer.finish()
        });
        written.map_err(|e| EditError::Io {
            file: file.to_owned(),
            message: format!("can't encode it: {e}"),
        })?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray16(width: u32, height: u32, f: impl Fn(u32, u32) -> u16) -> Vec<u8> {
        let mut data = Vec::new();
        for r in 0..height {
            for c in 0..width {
                data.extend_from_slice(&f(c, r).to_be_bytes());
            }
        }
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn a_rectangle_written_and_encoded_reads_back_and_leaves_every_other_pixel() {
        let png = gray16(9, 7, |c, r| (r * 100 + c) as u16);
        let mut image = Image::decode("h.png", &png).unwrap();
        assert_eq!(image.size(), (9, 7));
        assert_eq!(image.pixel_bytes(), 2);
        let before = image.read(2, 3, 4, 2).unwrap();
        assert_eq!(&before.bytes[..2], &302u16.to_be_bytes());
        let after = ImageRect {
            bytes: vec![0xab; before.bytes.len()],
            ..before.clone()
        };
        assert!(image.write(&after));
        let again = Image::decode("h.png", &image.encode("h.png").unwrap()).unwrap();
        assert_eq!(again.read(2, 3, 4, 2).unwrap(), after);
        for r in 0..7 {
            for c in 0..9 {
                if (2..6).contains(&c) && (3..5).contains(&r) {
                    continue;
                }
                let px = again.read(c, r, 1, 1).unwrap().bytes;
                assert_eq!(px, ((r * 100 + c) as u16).to_be_bytes());
            }
        }
    }

    #[test]
    fn a_rectangle_outside_the_image_or_of_the_wrong_size_writes_nothing() {
        let mut image = Image::decode("h.png", &gray16(4, 4, |_, _| 7)).unwrap();
        assert!(image.read(2, 2, 3, 1).is_none());
        let wrong = ImageRect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
            bytes: vec![0; 3],
        };
        assert!(!image.write(&wrong));
        let outside = ImageRect {
            x: 3,
            y: 3,
            width: 2,
            height: 1,
            bytes: vec![0; 4],
        };
        assert!(!image.write(&outside));
        assert!(image.data().chunks(2).all(|s| s == 7u16.to_be_bytes()));
        assert!(Image::decode("h.png", b"not a png").is_err());
    }
}
