//! Property and unit tests for `images::pixels`.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ImageEncoder, RgbaImage};
use proptest::prelude::*;

use super::names::{ImageError, ImageFormatHint};
use super::pixels::*;

fn arb_image(max_dim: u32) -> impl Strategy<Value = RgbaImage> {
    (1..=max_dim, 1..=max_dim).prop_flat_map(|(w, h)| {
        proptest::collection::vec(any::<u8>(), (w * h * 4) as usize)
            .prop_map(move |data| RgbaImage::from_raw(w, h, data).unwrap())
    })
}

fn encode_with(img: &RgbaImage, c: CompressionType, f: FilterType) -> Vec<u8> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, c, f)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Insert a tEXt chunk right after IHDR (8-byte signature + 25-byte IHDR chunk).
fn with_text_chunk(png: &[u8], key: &str, value: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"tEXt");
    body.extend_from_slice(key.as_bytes());
    body.push(0);
    body.extend_from_slice(value.as_bytes());
    let len = (body.len() - 4) as u32;
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&len.to_be_bytes());
    chunk.extend_from_slice(&body);
    chunk.extend_from_slice(&crc32(&body).to_be_bytes());
    let mut out = png[..33].to_vec();
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&png[33..]);
    out
}

fn hash_of_png(bytes: &[u8]) -> String {
    pixel_hash(&decode(bytes, ImageFormatHint::Png).unwrap())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    // Feature: rich-markdown-capture, Property 9: Pixel hash is invariant to PNG encoding/metadata
    // **Validates: Requirements 10.4**
    #[test]
    fn pixel_hash_invariant_to_encoding_and_metadata(
        img in arb_image(64),
        key in "[A-Za-z]{1,20}",
        value in "[ -~]{0,40}",
    ) {
        let original = pixel_hash(&DecodedImage { rgba: img.clone() });
        let fast = encode_with(&img, CompressionType::Fast, FilterType::NoFilter);
        let best = encode_with(&img, CompressionType::Best, FilterType::Adaptive);
        let tagged = with_text_chunk(&best, &key, &value);
        prop_assert_eq!(&hash_of_png(&fast), &original);
        prop_assert_eq!(&hash_of_png(&best), &original);
        prop_assert_eq!(&hash_of_png(&tagged), &original);
    }

    // Feature: rich-markdown-capture, Property 10: Scaled images never exceed the maximum edge
    // **Validates: Requirements 4.7**
    #[test]
    fn scaled_images_never_exceed_max_edge(img in arb_image(64), max_edge in 1u32..=80) {
        let src = DecodedImage { rgba: img };
        let out = scale_to_fit(&src, max_edge);
        prop_assert!(out.rgba.width() <= max_edge);
        prop_assert!(out.rgba.height() <= max_edge);
        prop_assert!(out.rgba.width() >= 1 && out.rgba.height() >= 1);
        if src.rgba.width() <= max_edge && src.rgba.height() <= max_edge {
            prop_assert_eq!(out.rgba.as_raw(), src.rgba.as_raw());
            prop_assert_eq!(out.rgba.dimensions(), src.rgba.dimensions());
        }
    }
}

#[test]
fn real_5000x100_image_scales_to_4096() {
    let src = DecodedImage {
        rgba: RgbaImage::from_fn(5000, 100, |x, y| {
            image::Rgba([(x % 251) as u8, (y % 251) as u8, 9, 255])
        }),
    };
    let out = scale_to_fit(&src, MAX_EDGE);
    assert_eq!(out.rgba.width(), 4096);
    assert!(out.rgba.height() <= 4096 && out.rgba.height() >= 1);
}

#[test]
fn text_chunk_helper_produces_decodable_png_with_same_pixels() {
    let img = RgbaImage::from_fn(3, 3, |x, y| image::Rgba([x as u8 * 40, y as u8 * 40, 1, 200]));
    let png = encode_with(&img, CompressionType::Default, FilterType::Sub);
    let tagged = with_text_chunk(&png, "Comment", "hello");
    assert!(tagged.windows(4).any(|w| w == b"tEXt"));
    assert_eq!(hash_of_png(&png), hash_of_png(&tagged));
}

#[test]
fn payload_at_exact_limit_passes_and_one_byte_over_fails() {
    // A real encode whose size becomes the limit, then limit - 1.
    let img = DecodedImage {
        rgba: RgbaImage::from_fn(16, 16, |x, y| image::Rgba([(x * 13) as u8, (y * 7) as u8, 3, 255])),
    };
    let len = encode_png_checked(&img, &ImagePolicy::default()).unwrap().len() as u64;
    let at = ImagePolicy { max_edge: MAX_EDGE, max_png_bytes: len };
    assert_eq!(encode_png_checked(&img, &at).unwrap().len() as u64, len);
    let over = ImagePolicy { max_edge: MAX_EDGE, max_png_bytes: len - 1 };
    assert!(matches!(encode_png_checked(&img, &over), Err(ImageError::TooLarge)));
    // The default cap is exactly 10,485,760 bytes.
    assert_eq!(MAX_PNG_BYTES, 10_485_760);
    assert_eq!(ImagePolicy::default().max_png_bytes, 10_485_760);
}

#[test]
fn oversized_png_is_rejected_by_prepare_image_without_output() {
    // Random-ish noise at 2400x2400 encodes to well over 10 MB.
    let mut state = 0x1234_5678u32;
    let img = RgbaImage::from_fn(2400, 2400, |_, _| {
        let mut px = [0u8; 4];
        for p in px.iter_mut() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *p = (state >> 24) as u8;
        }
        image::Rgba(px)
    });
    let png = encode_with(&img, CompressionType::Fast, FilterType::NoFilter);
    assert!(png.len() as u64 > MAX_PNG_BYTES);
    assert!(matches!(
        prepare_image(&png, ImageFormatHint::Png),
        Err(ImageError::TooLarge)
    ));
}

fn dib_header(size: u32, w: i32, h: i32, bits: u16) -> Vec<u8> {
    let mut d = Vec::new();
    d.extend_from_slice(&size.to_le_bytes());
    d.extend_from_slice(&w.to_le_bytes());
    d.extend_from_slice(&h.to_le_bytes());
    d.extend_from_slice(&1u16.to_le_bytes());
    d.extend_from_slice(&bits.to_le_bytes());
    d.resize(size as usize, 0);
    d
}

#[test]
fn dib_payload_decodes() {
    let mut d = dib_header(40, 2, 2, 24);
    d.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]); // bottom row: red, green
    d.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]); // top row: blue, white
    let img = decode(&d, ImageFormatHint::Dib).unwrap();
    assert_eq!(img.rgba.dimensions(), (2, 2));
    assert_eq!(img.rgba.get_pixel(0, 0).0, [0, 0, 255, 255]);
    assert_eq!(img.rgba.get_pixel(1, 0).0, [255, 255, 255, 255]);
    assert_eq!(img.rgba.get_pixel(0, 1).0, [255, 0, 0, 255]);
    assert_eq!(img.rgba.get_pixel(1, 1).0, [0, 255, 0, 255]);
}

#[test]
fn dibv5_payload_decodes() {
    let mut d = dib_header(124, 1, 1, 24);
    d.extend_from_slice(&[10, 20, 30, 0]);
    let img = decode(&d, ImageFormatHint::DibV5).unwrap();
    assert_eq!(img.rgba.dimensions(), (1, 1));
    assert_eq!(img.rgba.get_pixel(0, 0).0, [30, 20, 10, 255]);
}

#[test]
fn jpeg_header_is_unsupported_and_named() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0];
    match decode(&jpeg, ImageFormatHint::Unknown) {
        Err(ImageError::Unsupported(name)) => assert_eq!(name, "JPEG"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn truncated_png_is_unreadable() {
    let img = RgbaImage::from_fn(32, 32, |x, y| image::Rgba([x as u8, y as u8, 5, 255]));
    let png = encode_with(&img, CompressionType::Default, FilterType::Adaptive);
    let cut = &png[..png.len() / 2];
    assert!(matches!(
        decode(cut, ImageFormatHint::Png),
        Err(ImageError::Unreadable)
    ));
    // Sanity: Cursor import is used by decoders elsewhere; keep the intact file valid.
    assert!(image::ImageReader::with_format(Cursor::new(&png), image::ImageFormat::Png)
        .decode()
        .is_ok());
}
