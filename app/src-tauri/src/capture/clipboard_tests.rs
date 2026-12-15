//! Tests for the pure parts of the clipboard path (task 11.4). Live clipboard behavior with a
//! real browser, AI tool or snipping tool is not automated; see HARDENING.md.

use super::clipboard::{build_cf_html, ClipboardImage, ClipboardSnapshot};
use super::{assemble, decide, Foreground};
use crate::images::ImageFormatHint;
use crate::markdown::fallback::{COMPONENT_MARKDOWN, FAIL_STAGE};
use image::{ImageEncoder, RgbaImage};

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    out
}

/// A 2x2, 24-bit bottom-up DIB, as Windows puts it on the clipboard as `CF_DIB`.
fn dib_2x2() -> Vec<u8> {
    let mut d = Vec::new();
    d.extend_from_slice(&40u32.to_le_bytes());
    d.extend_from_slice(&2i32.to_le_bytes());
    d.extend_from_slice(&2i32.to_le_bytes());
    d.extend_from_slice(&1u16.to_le_bytes());
    d.extend_from_slice(&24u16.to_le_bytes());
    d.resize(40, 0);
    d.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
    d.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]);
    d
}

fn image_snap(bytes: Vec<u8>, hint: ImageFormatHint, text: Option<&str>, html: Option<&str>) -> ClipboardSnapshot {
    ClipboardSnapshot {
        text: text.map(str::to_string),
        html: html.map(str::to_string),
        image: Some(ClipboardImage { bytes, hint }),
    }
}

fn text_snap(text: &str, html: Option<&str>) -> ClipboardSnapshot {
    ClipboardSnapshot { text: Some(text.into()), html: html.map(str::to_string), image: None }
}

#[test]
fn dib_on_the_clipboard_becomes_an_image() {
    let d = decide(&image_snap(dib_2x2(), ImageFormatHint::Dib, None, None));
    let img = d.image.expect("image chosen").expect("DIB decodes");
    assert_eq!((img.width, img.height), (2, 2));
    assert!(img.png_bytes.starts_with(b"\x89PNG"));
}

#[test]
fn html_header_rebuild_round_trips_through_extract_fragment() {
    for frag in ["<p>héllo 日本</p>", "<b>x</b>", "<table><tr><td>a|b</td></tr></table>"] {
        let bytes = build_cf_html(frag);
        let raw = &bytes[..bytes.len() - 1]; // the reader stops at the NUL
        assert_eq!(super::cf_html::extract_fragment(raw).as_deref(), Some(frag));
    }
}

#[test]
fn image_plus_text_saves_markdown_and_no_image() {
    let d = decide(&image_snap(png(4, 4), ImageFormatHint::Png, Some("Hello"), Some("<p><b>Hello</b></p>")));
    assert!(d.image.is_none(), "Req 4.4");
    assert_eq!(d.text.text, "**Hello**");
}

#[test]
fn image_plus_empty_text_saves_the_image() {
    for (text, html) in [(None, None), (Some(""), None), (Some("  \n"), Some("<div> </div>"))] {
        let d = decide(&image_snap(png(4, 4), ImageFormatHint::Png, text, html));
        assert!(d.image.is_some_and(|r| r.is_ok()), "Req 4.5: {text:?} {html:?}");
    }
}

#[test]
fn image_copied_from_a_page_with_only_an_img_tag_saves_the_image() {
    // A browser "Copy image" puts the bitmap plus `<img>` HTML on the clipboard. The image
    // reference is not a text character, so the bitmap is saved (Req 4.5, 4.18).
    let d = decide(&image_snap(
        png(4, 4),
        ImageFormatHint::Png,
        None,
        Some("<img src=\"https://cdn.example.com/x.png\" alt=\"chart\">"),
    ));
    assert!(d.image.is_some_and(|r| r.is_ok()));
}

#[test]
fn unreadable_image_reports_the_approved_error_and_no_text() {
    let fg = Foreground::default();
    let sel = image_snap(vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10], ImageFormatHint::Unknown, None, None);
    let g = assemble(&ClipboardSnapshot::default(), Some(&sel), &fg);
    assert_eq!(g.payload.image_error.as_deref(), Some("Can't save this image. JPEG images aren't supported."));
    assert!(g.payload.pending_image.is_none() && g.staged_image.is_none());
    assert_eq!(g.payload.selected, "");
}

#[test]
fn selection_text_and_fallback_flag_reach_the_payload() {
    let fg = Foreground { title: "Chat - ChatGPT".into(), process: "chrome.exe".into(), pid: 1 };
    let g = assemble(&text_snap("old", None), Some(&text_snap("plain only", None)), &fg);
    assert_eq!(g.payload.selected, "plain only");
    assert!(g.payload.plain_text_fallback);
    assert_eq!(g.payload.clipboard, "old");
    assert_eq!((g.payload.source_app.as_str(), g.payload.source_title.as_str()), ("chrome.exe", "Chat - ChatGPT"));

    let g = assemble(&text_snap("old", None), Some(&text_snap("x", Some("<h1>x</h1>"))), &fg);
    assert_eq!(g.payload.selected, "# x");
    assert!(!g.payload.plain_text_fallback);
}

#[test]
fn image_selection_is_staged_with_its_size() {
    let sel = image_snap(png(5, 3), ImageFormatHint::Png, None, None);
    let g = assemble(&ClipboardSnapshot::default(), Some(&sel), &Foreground::default());
    let p = g.payload.pending_image.expect("pending image");
    assert_eq!((p.width, p.height), (5, 3));
    assert_eq!(g.staged_image.map(|i| (i.width, i.height)), Some((5, 3)));
    assert!(g.payload.clipboard_image.is_none());
}

#[test]
fn no_selection_offers_the_previous_clipboard_with_html_and_image() {
    let previous = image_snap(png(2, 2), ImageFormatHint::Png, Some("t"), Some("<p><em>t</em></p>"));
    for selection in [None, Some(ClipboardSnapshot::default())] {
        let g = assemble(&previous, selection.as_ref(), &Foreground::default());
        assert_eq!(g.payload.selected, "");
        assert_eq!(g.payload.clipboard, "*t*", "converted by the same pipeline (Req 1.6)");
        assert!(!g.payload.clipboard_plain_text_fallback);
        assert_eq!(g.payload.clipboard_image.map(|i| (i.width, i.height)), Some((2, 2)));
        assert!(g.staged_clipboard_image.is_some());
        assert!(g.staged_image.is_none());
    }
}

#[test]
fn previous_plain_text_offer_carries_the_fallback_flag() {
    let g = assemble(&text_snap("just text", None), None, &Foreground::default());
    assert_eq!(g.payload.clipboard, "just text");
    assert!(g.payload.clipboard_plain_text_fallback);
}

#[test]
fn log_lines_name_only_the_component_never_content() {
    let secret = "PRIVATE-CLIPBOARD-TEXT";
    let sel = text_snap(secret, Some(&format!("<p>{secret}</p>")));
    FAIL_STAGE.with(|f| f.set(Some(COMPONENT_MARKDOWN)));
    let g = assemble(&ClipboardSnapshot::default(), Some(&sel), &Foreground::default());
    FAIL_STAGE.with(|f| f.set(None));
    assert_eq!(g.payload.selected, secret, "plain text kept (Req 8.2)");
    assert_eq!(g.log_lines, vec!["capture: markdown failed, saved as plain text".to_string()]);
    assert!(g.log_lines.iter().all(|l| !l.contains(secret)));
}
