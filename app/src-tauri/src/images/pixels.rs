//! Decode, scale, pixel hash and size-checked PNG encode for the image store.
//!
//! Everything here is pure bytes-in, bytes-out. Nothing touches the disk and
//! no error echoes image bytes.

use std::io::Cursor;

use image::codecs::png::PngEncoder;
use image::{ImageEncoder, ImageFormat, RgbaImage};
use sha2::{Digest, Sha256};

use super::names::{ImageError, ImageFormatHint};

pub const MAX_EDGE: u32 = 4096;
pub const MAX_PNG_BYTES: u64 = 10_485_760;
/// Refuse to even try decoding images that claim to be larger than this per edge.
const MAX_DECODE_EDGE: u32 = 16_384;

#[derive(Debug, Clone, Copy)]
pub struct ImagePolicy {
    pub max_edge: u32,
    pub max_png_bytes: u64,
}

impl Default for ImagePolicy {
    fn default() -> Self {
        ImagePolicy {
            max_edge: MAX_EDGE,
            max_png_bytes: MAX_PNG_BYTES,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub rgba: RgbaImage,
}

#[derive(Debug)]
pub struct PreparedImage {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub pixel_hash: String,
}

enum Sniffed {
    Png,
    Bmp,
    Other(&'static str),
    Unknown,
}

fn sniff(bytes: &[u8]) -> Sniffed {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Sniffed::Png
    } else if bytes.starts_with(b"BM") {
        Sniffed::Bmp
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Sniffed::Other("JPEG")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Sniffed::Other("GIF")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Sniffed::Other("WebP")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Sniffed::Other("TIFF")
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        Sniffed::Other("ICO")
    } else {
        Sniffed::Unknown
    }
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Prepend a 14-byte BITMAPFILEHEADER to a raw DIB payload. Returns the
/// complete BMP file bytes, or `None` when the header is not a known DIB header.
fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let header_size = le_u32(dib, 0)?;
    let (bit_count, compression, colors_used) = match header_size {
        12 => (le_u16(dib, 10)? as u32, 0u32, 0u32),
        40 | 52 | 56 | 108 | 124 => (
            le_u16(dib, 14)? as u32,
            le_u32(dib, 16)?,
            le_u32(dib, 32)?,
        ),
        _ => return None,
    };
    let entry = if header_size == 12 { 3u64 } else { 4u64 };
    let table_entries: u64 = if bit_count <= 8 {
        if colors_used != 0 {
            colors_used as u64
        } else {
            1u64 << bit_count
        }
    } else {
        colors_used as u64
    };
    let masks: u64 = if header_size == 40 {
        match compression {
            3 => 12,
            6 => 16,
            _ => 0,
        }
    } else {
        0
    };
    let offset = 14u64 + header_size as u64 + masks + table_entries * entry;
    let total = 14u64 + dib.len() as u64;
    if offset > total || total > u32::MAX as u64 {
        return None;
    }
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(dib);
    Some(out)
}

fn decode_with_format(bytes: &[u8], format: ImageFormat) -> Result<RgbaImage, ImageError> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE);
    limits.max_image_height = Some(MAX_DECODE_EDGE);
    reader.limits(limits);
    reader
        .decode()
        .map(|img| img.to_rgba8())
        .map_err(|_| ImageError::Unreadable)
}

/// Decode PNG, BMP, or a raw DIB / DIBV5 payload. Anything else is
/// `Unsupported` with the detected format name (empty when it cannot be named).
/// A recognized format whose pixels cannot be decoded is `Unreadable`.
pub fn decode(bytes: &[u8], hint: ImageFormatHint) -> Result<DecodedImage, ImageError> {
    let rgba = match sniff(bytes) {
        Sniffed::Png => decode_with_format(bytes, ImageFormat::Png)?,
        Sniffed::Bmp => decode_with_format(bytes, ImageFormat::Bmp)?,
        Sniffed::Other(name) => return Err(ImageError::Unsupported(name.to_string())),
        Sniffed::Unknown => match hint {
            ImageFormatHint::Dib | ImageFormatHint::DibV5 => {
                let bmp = dib_to_bmp(bytes).ok_or(ImageError::Unreadable)?;
                let mut img = decode_with_format(&bmp, ImageFormat::Bmp)?;
                if hint == ImageFormatHint::Dib && le_u32(bytes, 0) == Some(40) {
                    // Plain CF_DIB leaves the fourth byte of 32-bit pixels unused
                    // (usually 0). Treat it as opaque, not fully transparent.
                    for p in img.pixels_mut() {
                        p.0[3] = 255;
                    }
                }
                img
            }
            _ => return Err(ImageError::Unsupported(String::new())),
        },
    };
    if rgba.width() == 0 || rgba.height() == 0 {
        return Err(ImageError::Unreadable);
    }
    Ok(DecodedImage { rgba })
}

/// Scale so the longest edge is at most `max_edge`, keeping the aspect ratio.
/// Returns an unchanged copy when already within bounds.
pub fn scale_to_fit(img: &DecodedImage, max_edge: u32) -> DecodedImage {
    let (w, h) = img.rgba.dimensions();
    let longest = w.max(h);
    if longest <= max_edge || max_edge == 0 {
        return img.clone();
    }
    let nw = ((w as u64 * max_edge as u64) / longest as u64).max(1) as u32;
    let nh = ((h as u64 * max_edge as u64) / longest as u64).max(1) as u32;
    let rgba = image::imageops::resize(&img.rgba, nw, nh, image::imageops::FilterType::Triangle);
    DecodedImage { rgba }
}

/// SHA-256 over `width_le || height_le || rgba_bytes`, lowercase hex.
pub fn pixel_hash(img: &DecodedImage) -> String {
    let mut h = Sha256::new();
    h.update(img.rgba.width().to_le_bytes());
    h.update(img.rgba.height().to_le_bytes());
    h.update(img.rgba.as_raw());
    let digest = h.finalize();
    let mut s = String::with_capacity(64);
    for b in digest.iter() {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// PNG-encode; `TooLarge` when the result exceeds `policy.max_png_bytes`.
/// Writes nothing to disk.
pub fn encode_png_checked(img: &DecodedImage, policy: &ImagePolicy) -> Result<Vec<u8>, ImageError> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            img.rgba.as_raw(),
            img.rgba.width(),
            img.rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|_| ImageError::Unreadable)?;
    if out.len() as u64 > policy.max_png_bytes {
        return Err(ImageError::TooLarge);
    }
    Ok(out)
}

/// decode, scale, hash, encode, in that order.
pub fn prepare_image(bytes: &[u8], hint: ImageFormatHint) -> Result<PreparedImage, ImageError> {
    let policy = ImagePolicy::default();
    let decoded = decode(bytes, hint)?;
    let scaled = scale_to_fit(&decoded, policy.max_edge);
    let pixel_hash = pixel_hash(&scaled);
    let png_bytes = encode_png_checked(&scaled, &policy)?;
    Ok(PreparedImage {
        png_bytes,
        width: scaled.rgba.width(),
        height: scaled.rgba.height(),
        pixel_hash,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(img: &RgbaImage) -> Vec<u8> {
        encode_png_checked(
            &DecodedImage { rgba: img.clone() },
            &ImagePolicy {
                max_edge: MAX_EDGE,
                max_png_bytes: u64::MAX,
            },
        )
        .unwrap()
    }

    fn gradient(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 7, 255]))
    }

    #[test]
    fn png_roundtrip_prepares() {
        let src = gradient(10, 6);
        let p = prepare_image(&png_of(&src), ImageFormatHint::Png).unwrap();
        assert_eq!((p.width, p.height), (10, 6));
        assert_eq!(p.pixel_hash.len(), 64);
    }

    #[test]
    fn scale_caps_longest_edge_at_4096() {
        let src = DecodedImage {
            rgba: gradient(5000, 100),
        };
        let out = scale_to_fit(&src, MAX_EDGE);
        assert_eq!(out.rgba.width(), 4096);
        assert_eq!(out.rgba.height(), 81);
        let small = scale_to_fit(&src, 6000);
        assert_eq!(small.rgba.dimensions(), (5000, 100));
    }

    #[test]
    fn ten_megabyte_boundary() {
        let img = DecodedImage {
            rgba: gradient(8, 8),
        };
        let len = encode_png_checked(&img, &ImagePolicy::default()).unwrap().len() as u64;
        let at = ImagePolicy {
            max_edge: MAX_EDGE,
            max_png_bytes: len,
        };
        assert_eq!(encode_png_checked(&img, &at).unwrap().len() as u64, len);
        let under = ImagePolicy {
            max_edge: MAX_EDGE,
            max_png_bytes: len - 1,
        };
        assert!(matches!(
            encode_png_checked(&img, &under),
            Err(ImageError::TooLarge)
        ));
        assert_eq!(MAX_PNG_BYTES, 10 * 1024 * 1024);
    }

    fn dib_2x2_24bpp() -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(&40u32.to_le_bytes());
        d.extend_from_slice(&2i32.to_le_bytes());
        d.extend_from_slice(&2i32.to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&24u16.to_le_bytes());
        d.extend_from_slice(&[0u8; 24]); // compression..important colors = 0
        // bottom row first, BGR, rows padded to 8 bytes
        d.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]); // red, green
        d.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]); // blue, white
        d
    }

    #[test]
    fn dib_payload_decodes() {
        let img = decode(&dib_2x2_24bpp(), ImageFormatHint::Dib).unwrap();
        assert_eq!(img.rgba.dimensions(), (2, 2));
        // top-left is the second stored row's first pixel: blue
        assert_eq!(img.rgba.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(img.rgba.get_pixel(0, 1).0, [255, 0, 0, 255]);
    }

    #[test]
    fn dibv5_payload_decodes() {
        let mut d = Vec::new();
        d.extend_from_slice(&124u32.to_le_bytes());
        d.extend_from_slice(&1i32.to_le_bytes());
        d.extend_from_slice(&1i32.to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&24u16.to_le_bytes());
        d.extend_from_slice(&[0u8; 108]); // rest of the 124-byte header
        d.extend_from_slice(&[10, 20, 30, 0]); // one BGR pixel + row padding
        let img = decode(&d, ImageFormatHint::DibV5).unwrap();
        assert_eq!(img.rgba.dimensions(), (1, 1));
        assert_eq!(img.rgba.get_pixel(0, 0).0, [30, 20, 10, 255]);
    }

    #[test]
    fn jpeg_is_unsupported_and_named() {
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0];
        match decode(&jpeg, ImageFormatHint::Unknown) {
            Err(ImageError::Unsupported(name)) => assert_eq!(name, "JPEG"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn truncated_png_is_unreadable() {
        let png = png_of(&gradient(32, 32));
        let cut = &png[..png.len() / 2];
        assert!(matches!(
            prepare_image(cut, ImageFormatHint::Png),
            Err(ImageError::Unreadable)
        ));
    }

    #[test]
    fn unknown_bytes_are_unsupported_without_name() {
        match decode(b"hello world", ImageFormatHint::Unknown) {
            Err(ImageError::Unsupported(name)) => assert!(name.is_empty()),
            other => panic!("unexpected {other:?}"),
        }
    }
}
