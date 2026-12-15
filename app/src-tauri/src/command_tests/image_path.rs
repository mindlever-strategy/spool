//! Image path through the save commands (task 13.4).

use super::{file_count, png, Env};
use crate::capture::clipboard::{ClipboardImage, ClipboardSnapshot};
use crate::capture::{assemble, Foreground};
use crate::image_items::ImageMeta;
use crate::images::ImageFormatHint;
use crate::{commit_image_in, decide_dropped_image, save_dropped_image_in, store_capture_in};
use crate::db;
use image::{ImageEncoder, RgbaImage};

fn snap(image: Vec<u8>, text: Option<&str>, html: Option<&str>) -> ClipboardSnapshot {
    ClipboardSnapshot {
        text: text.map(str::to_string),
        html: html.map(str::to_string),
        image: Some(ClipboardImage { bytes: image, hint: ImageFormatHint::Png }),
    }
}

/// Runs a hotkey capture whose selection is `sel` and saves what the popup would save.
fn hotkey_save(env: &Env, sel: &ClipboardSnapshot) -> Result<crate::SaveResult, String> {
    let fg = Foreground { title: "Chart - ChatGPT".into(), process: "chrome.exe".into(), pid: 4 };
    let g = assemble(&ClipboardSnapshot::default(), Some(sel), &fg);
    if let Some(e) = g.payload.image_error {
        return Err(e);
    }
    match g.staged_image {
        Some(img) => {
            let meta = ImageMeta {
                source_app: g.payload.source_app,
                source_title: g.payload.source_title,
                ..Default::default()
            };
            commit_image_in(&env.conn, &env.images_dir(), false, &img, meta, "hotkey")
        }
        None => {
            let cap = db::NewCapture { content: g.payload.selected, ..Default::default() };
            store_capture_in(&env.conn, false, cap, "hotkey")
        }
    }
}

fn item(env: &Env, id: i64) -> db::Item {
    db::get_item(&env.conn, id).unwrap().unwrap()
}

#[test]
fn hotkey_image_only_capture_creates_an_image_item() {
    let env = Env::new("hk-img");
    let saved = hotkey_save(&env, &snap(png(6, 4, 1), None, None)).unwrap();
    let it = item(&env, saved.id);
    assert_eq!(it.images.len(), 1);
    assert!(it.content.starts_with("![Image](recall-image:"));
    assert_eq!(it.source_app, "ChatGPT");
    assert_eq!(file_count(&env.images_dir()), 1);
    let ev: String = env.conn.query_row("SELECT kind FROM events WHERE item_id = ?1", [saved.id], |r| r.get(0)).unwrap();
    assert_eq!(ev, "capture");
}

#[test]
fn image_plus_text_creates_a_markdown_item_and_no_image() {
    let env = Env::new("hk-both");
    let saved = hotkey_save(&env, &snap(png(6, 4, 2), Some("Total"), Some("<p><b>Total</b></p>"))).unwrap();
    let it = item(&env, saved.id);
    assert_eq!(it.content, "**Total**");
    assert!(it.images.is_empty());
    assert_eq!(file_count(&env.images_dir()), 0, "Req 4.4");
}

#[test]
fn image_plus_empty_text_creates_an_image_item() {
    let env = Env::new("hk-empty");
    let saved = hotkey_save(&env, &snap(png(6, 4, 3), Some(" "), Some("<div></div>"))).unwrap();
    assert_eq!(item(&env, saved.id).images.len(), 1, "Req 4.5");
}

#[test]
fn image_above_4096_pixels_is_stored_scaled() {
    let env = Env::new("hk-big");
    let saved = hotkey_save(&env, &snap(png(5000, 20, 4), None, None)).unwrap();
    let img = &item(&env, saved.id).images[0];
    assert_eq!(img.width, 4096);
    assert!(img.height <= 17 && img.height >= 16, "aspect ratio kept: {}", img.height);
    let stored = std::fs::read(env.images_dir().join(&img.file_name)).unwrap();
    let decoded = image::load_from_memory(&stored).unwrap();
    assert_eq!(decoded.width(), 4096);
}

#[test]
fn image_over_10_mb_creates_no_item_and_no_file() {
    let env = Env::new("hk-huge");
    // Noise does not compress, so 2400x2400 RGBA encodes to well over 10 MB.
    let mut state = 0x9E37_79B9u32;
    let noise = RgbaImage::from_fn(2400, 2400, |_, _| {
        let mut px = [0u8; 4];
        for p in px.iter_mut() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *p = (state >> 24) as u8;
        }
        image::Rgba(px)
    });
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut bytes,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::NoFilter,
    )
    .write_image(noise.as_raw(), 2400, 2400, image::ExtendedColorType::Rgba8)
    .unwrap();
    let e = hotkey_save(&env, &snap(bytes, None, None)).unwrap_err();
    assert_eq!(e, "This image is over the 10 MB limit, so it wasn't saved.");
    let n: i64 = env.conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
    assert_eq!(file_count(&env.images_dir()), 0);
}

#[test]
fn dropped_jpeg_errors_with_the_format_named() {
    let env = Env::new("drop-jpeg");
    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0];
    let d = decide_dropped_image(&env.dir, jpeg, None);
    let e = save_dropped_image_in(&env.conn, &env.dir, false, d, None, Default::default()).unwrap_err();
    assert_eq!(e, "Can't save this image. JPEG images aren't supported.");
    assert_eq!(file_count(&env.images_dir()), 0);
}

#[test]
fn dropped_image_with_html_text_saves_markdown() {
    let env = Env::new("drop-html");
    let d = decide_dropped_image(&env.dir, png(3, 3, 5), Some("<p>Caption <em>here</em></p><img src=\"https://x.test/a.png\">"));
    let saved = save_dropped_image_in(&env.conn, &env.dir, false, d, None, Default::default()).unwrap();
    let it = item(&env, saved.id);
    assert!(it.content.starts_with("Caption *here*"), "{}", it.content);
    assert!(it.images.is_empty());
    assert_eq!(file_count(&env.images_dir()), 0);
}

#[test]
fn dropped_image_from_a_browser_saves_the_image() {
    // A browser image drag carries `<img>` HTML with no text: the bytes are saved (Req 4.18).
    let env = Env::new("drop-img");
    let d = decide_dropped_image(&env.dir, png(3, 3, 6), Some("<img src=\"https://cdn.test/x.png\" alt=\"logo\">"));
    let saved = save_dropped_image_in(&env.conn, &env.dir, false, d, Some(999), ("chrome.exe".into(), String::new())).unwrap();
    let it = item(&env, saved.id);
    assert_eq!(it.images.len(), 1);
    assert_eq!(it.project_id, None, "a missing project falls back to the Inbox");
    assert_eq!(file_count(&env.images_dir()), 1);
}

#[test]
fn bmp_drop_decodes_without_a_hint() {
    let env = Env::new("drop-bmp");
    let img = RgbaImage::from_fn(4, 2, |x, _| image::Rgba([x as u8 * 40, 0, 0, 255]));
    let mut bmp = Vec::new();
    image::codecs::bmp::BmpEncoder::new(&mut bmp)
        .write_image(img.as_raw(), 4, 2, image::ExtendedColorType::Rgba8)
        .unwrap();
    let d = decide_dropped_image(&env.dir, bmp, None);
    let saved = save_dropped_image_in(&env.conn, &env.dir, false, d, None, Default::default()).unwrap();
    assert_eq!((item(&env, saved.id).images[0].width, item(&env, saved.id).images[0].height), (4, 2));
}
