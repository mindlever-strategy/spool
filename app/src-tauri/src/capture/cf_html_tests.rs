//! CF_HTML fragment extraction tests (Req 1.2, 8.8).

use super::cf_html::extract_fragment;

const HDR_LEN: usize =
    "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n"
        .len();

/// Builds a CF_HTML payload whose offsets are true byte offsets.
fn build(pre: &str, body: &str, post: &str) -> Vec<u8> {
    let sh = HDR_LEN;
    let sf = sh + pre.len();
    let ef = sf + body.len();
    let eh = ef + post.len();
    format!(
        "Version:0.9\r\nStartHTML:{sh:010}\r\nEndHTML:{eh:010}\r\nStartFragment:{sf:010}\r\nEndFragment:{ef:010}\r\n{pre}{body}{post}"
    )
    .into_bytes()
}

const PRE_M: &str = "<html><body><!--StartFragment-->";
const POST_M: &str = "<!--EndFragment--></body></html>";

#[test]
fn header_with_markers_returns_fragment_only() {
    let raw = build(PRE_M, "<p>hello <b>world</b></p>", POST_M);
    assert_eq!(extract_fragment(&raw).unwrap(), "<p>hello <b>world</b></p>");
}

#[test]
fn header_without_markers_uses_fragment_offsets() {
    let raw = build("<html><body>", "<p>plain</p>", "</body></html>");
    assert_eq!(extract_fragment(&raw).unwrap(), "<p>plain</p>");
}

#[test]
fn header_with_only_html_offsets_returns_html_range() {
    let html = "<p>ab</p>";
    let sh = "StartHTML:0000000000\r\nEndHTML:0000000000\r\n".len();
    let raw = format!(
        "StartHTML:{:010}\r\nEndHTML:{:010}\r\n{html}trailing",
        sh,
        sh + html.len()
    );
    assert_eq!(extract_fragment(raw.as_bytes()).unwrap(), html);
}

#[test]
fn wrong_offsets_fall_back_to_markers() {
    let raw = b"Version:0.9\r\nStartFragment:9999\r\nEndFragment:5\r\n<b><!--StartFragment--><i>a</i><!--EndFragment--></b>";
    assert_eq!(extract_fragment(raw).unwrap(), "<i>a</i>");
}

#[test]
fn offsets_past_end_fall_back_to_markers() {
    let raw = b"StartFragment:0000000010\r\nEndFragment:0000999999\r\n<!--StartFragment-->x<!--EndFragment-->";
    assert_eq!(extract_fragment(raw).unwrap(), "x");
}

#[test]
fn wrong_offsets_and_no_markers_return_all_input() {
    let raw = b"StartFragment:50\r\nEndFragment:10\r\n<p>body</p>";
    let s = extract_fragment(raw).unwrap();
    assert!(s.contains("<p>body</p>"));
}

#[test]
fn no_header_returns_html_unchanged() {
    assert_eq!(extract_fragment(b"<p>x</p>").unwrap(), "<p>x</p>");
}

#[test]
fn no_header_with_markers_returns_between_markers() {
    let raw = b"<html><!--StartFragment--><p>m</p><!--EndFragment--></html>";
    assert_eq!(extract_fragment(raw).unwrap(), "<p>m</p>");
}

#[test]
fn empty_input_is_none() {
    assert_eq!(extract_fragment(b""), None);
}

#[test]
fn empty_fragment_between_markers_does_not_yield_empty_some() {
    let raw = b"<!--StartFragment--><!--EndFragment-->";
    // Falls through to the whole input rather than an empty fragment.
    assert!(extract_fragment(raw).map_or(true, |s| !s.is_empty()));
}

#[test]
fn japanese_body_with_byte_offsets() {
    let body = "<p>日本語のテキスト 🙂 héllo</p>";
    // Byte length differs from char count; offsets must be bytes.
    assert!(body.len() > body.chars().count());
    let raw = build(PRE_M, body, POST_M);
    assert_eq!(extract_fragment(&raw).unwrap(), body);
}

#[test]
fn japanese_body_without_markers_uses_byte_offsets() {
    let body = "<p>こんにちは世界</p>";
    let raw = build("<html><body>", body, "</body></html>");
    assert_eq!(extract_fragment(&raw).unwrap(), body);
}

#[test]
fn japanese_body_with_wrong_offsets_uses_markers() {
    let body = "<p>日本語</p>";
    let raw = format!(
        "Version:0.9\r\nStartFragment:9999\r\nEndFragment:1\r\n<html>{PRE_M}{body}{POST_M}"
    );
    assert_eq!(extract_fragment(raw.as_bytes()).unwrap(), body);
}

#[test]
fn offsets_inside_multibyte_char_do_not_panic() {
    let raw = "StartFragment:00000030\nEndFragment:00000031\n日本語日本語".as_bytes();
    let s = extract_fragment(raw).unwrap();
    assert!(!s.is_empty());
}
