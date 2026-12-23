//! Reading texture images (ADR-018). The bytes come from a file the user picked
//! or from a project someone else wrote, so both limits apply before decoding.

use std::io::Cursor;

use image::{ImageReader, Limits, RgbaImage};
use kernel::ImageFormat;

/// Largest accepted side of a texture image (pixels).
pub const MAX_SIDE_PX: u32 = 8192;
/// Largest accepted image file.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// Memory one decode may take: the largest image in 16-bit RGBA.
const MAX_ALLOC: u64 = MAX_SIDE_PX as u64 * MAX_SIDE_PX as u64 * 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureError {
    /// Neither PNG nor JPEG.
    Format,
    /// More than [`MAX_BYTES`].
    FileTooBig,
    /// A side over [`MAX_SIDE_PX`].
    TooBig,
    /// Truncated, damaged or empty.
    Broken,
}

type Reader<'a> = ImageReader<Cursor<&'a [u8]>>;

fn reader(bytes: &[u8]) -> Result<(Reader<'_>, ImageFormat), TextureError> {
    if bytes.len() > MAX_BYTES {
        return Err(TextureError::FileTooBig);
    }
    // By content: a file's name says nothing about what is in it.
    let (format, codec) = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => (ImageFormat::Png, image::ImageFormat::Png),
        Ok(image::ImageFormat::Jpeg) => (ImageFormat::Jpeg, image::ImageFormat::Jpeg),
        _ => return Err(TextureError::Format),
    };
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), codec);
    reader.limits(limits);
    Ok((reader, format))
}

/// Format and size in pixels, from the header alone: nothing is decoded.
pub fn probe(bytes: &[u8]) -> Result<(ImageFormat, u32, u32), TextureError> {
    let (reader, format) = reader(bytes)?;
    let (w, h) = reader.into_dimensions().map_err(|_| TextureError::Broken)?;
    if w == 0 || h == 0 {
        return Err(TextureError::Broken);
    }
    if w > MAX_SIDE_PX || h > MAX_SIDE_PX {
        return Err(TextureError::TooBig);
    }
    Ok((format, w, h))
}

/// The picture as 8-bit RGBA, whatever its depth and color type.
pub fn decode(bytes: &[u8]) -> Result<RgbaImage, TextureError> {
    probe(bytes)?;
    let (reader, _) = reader(bytes)?;
    Ok(reader
        .decode()
        .map_err(|_| TextureError::Broken)?
        .into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageBuffer, ImageFormat as Codec, Luma, Rgb};

    fn encode(img: DynamicImage, codec: Codec) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, codec).unwrap();
        out.into_inner()
    }

    fn rgb(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(ImageBuffer::from_pixel(w, h, Rgb([200, 10, 30])))
    }

    /// The PNG with its header saying `w` x `h`, checksum and all.
    fn claiming(w: u32, h: u32) -> Vec<u8> {
        let mut png = encode(rgb(1, 1), Codec::Png);
        png[16..20].copy_from_slice(&w.to_be_bytes());
        png[20..24].copy_from_slice(&h.to_be_bytes());
        let mut crc = !0u32;
        for &b in &png[12..29] {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        png
    }

    #[test]
    fn png_and_jpeg_are_told_apart_by_content() {
        for (codec, format) in [
            (Codec::Png, ImageFormat::Png),
            (Codec::Jpeg, ImageFormat::Jpeg),
        ] {
            let bytes = encode(rgb(5, 3), codec);
            assert_eq!(probe(&bytes), Ok((format, 5, 3)));
            assert_eq!(decode(&bytes).unwrap().dimensions(), (5, 3));
        }
    }

    #[test]
    fn grey_and_sixteen_bit_become_rgba() {
        let grey = DynamicImage::ImageLuma16(ImageBuffer::from_pixel(2, 2, Luma([0x8080u16])));
        let out = decode(&encode(grey, Codec::Png)).unwrap();
        assert_eq!(out.get_pixel(1, 1).0, [128, 128, 128, 255]);
    }

    #[test]
    fn bad_input_is_refused() {
        assert_eq!(probe(b""), Err(TextureError::Format));
        assert_eq!(probe(b"not an image at all"), Err(TextureError::Format));
        assert_eq!(probe(b"GIF89a\x01\x00\x01\x00"), Err(TextureError::Format));
        assert_eq!(
            probe(&vec![0; MAX_BYTES + 1]),
            Err(TextureError::FileTooBig)
        );
        // A small file claiming a huge picture: refused from the header.
        assert_eq!(
            probe(&claiming(100_000, 100_000)),
            Err(TextureError::TooBig)
        );
        assert_eq!(
            probe(&claiming(MAX_SIDE_PX + 1, 1)),
            Err(TextureError::TooBig)
        );
        assert!(probe(&claiming(0, 0)).is_err());
        assert!(decode(&claiming(MAX_SIDE_PX, MAX_SIDE_PX)).is_err());
        let png = encode(rgb(64, 64), Codec::Png);
        for cut in [8, 20, 33, png.len() / 2] {
            assert!(decode(&png[..cut]).is_err(), "png cut at {cut}");
        }
        // A cut JPEG may still give a partial picture; it must only not panic.
        let jpg = encode(rgb(64, 64), Codec::Jpeg);
        for cut in 0..jpg.len() {
            let _ = decode(&jpg[..cut]);
        }
        assert!(decode(&jpg[..20]).is_err());
    }
}
