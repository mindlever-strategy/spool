//! Unit tests for the HTML sanitizer (Req 9.1 to 9.4).

use super::*;
use html5ever::serialize::{serialize, SerializeOpts};
use markup5ever_rcdom::SerializableHandle;

fn run(html: &str) -> String {
    let mut dom = parse_html(html);
    sanitize(&mut dom);
    let mut out = Vec::new();
    let handle: SerializableHandle = dom.document.clone().into();
    serialize(&mut out, &handle, SerializeOpts::default()).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn tab_split_javascript_scheme_is_dropped() {
    let out = run("<a href=\"java\tscript:alert(1)\">go</a>");
    assert!(!out.contains("href"), "{out}");
    assert!(out.contains("go"));
}

#[test]
fn newline_and_leading_control_chars_do_not_hide_scheme() {
    let out = run("<a href=\"\u{1}  jav\nascript:alert(1)\">go</a>");
    assert!(!out.contains("href"), "{out}");
    assert!(out.contains("go"));
}

#[test]
fn entity_encoded_schemes_are_dropped() {
    for href in [
        "&#106;avascript:alert(1)",
        "&#x6A;avascript:alert(1)",
        "javascript&colon;alert(1)",
        "java&Tab;script:alert(1)",
        "java&#9;script:alert(1)",
        "&#x20;&#106;avascript:alert(1)",
        "&#118;bscript:x",
        "dat&#97;:text/html,x",
    ] {
        let out = run(&format!("<a href=\"{href}\">txt</a>"));
        assert!(!out.contains("href"), "href kept for {href}: {out}");
        assert!(out.contains("txt"));
    }
}

#[test]
fn svg_inside_link_is_removed_and_link_kept() {
    let out = run("<a href=\"https://e.com\">before<svg onload=\"x()\"><circle/><text>vec</text></svg>after</a>");
    assert!(!out.contains("svg") && !out.contains("circle") && !out.contains("vec"));
    assert!(out.contains("href=\"https://e.com\""));
    assert!(out.contains("before") && out.contains("after"));
}

#[test]
fn style_attribute_removed_everywhere() {
    let out = run("<div style=\"display:none\"><span STYLE=\"x\">a</span><img style=\"y\" src=\"https://e.com/i.png\"></div>");
    assert!(!out.to_lowercase().contains("style"), "{out}");
    assert!(out.contains('a') && out.contains("https://e.com/i.png"));
}

#[test]
fn mailto_link_is_kept() {
    let out = run("<a href=\"mailto:a@b.co\">mail</a><a href=\" MAILTO:c@d.co\">m2</a>");
    assert!(out.contains("href=\"mailto:a@b.co\""));
    assert!(out.contains("MAILTO:c@d.co"));
}

#[test]
fn link_text_kept_when_url_dropped() {
    let out = run("<a href=\"vbscript:x\">keep <b>this</b> text</a><a href=\"file:///c:/x\">file</a>");
    assert!(!out.contains("href"), "{out}");
    assert!(out.contains("keep <b>this</b> text"));
    assert!(out.contains("file"));
}

#[test]
fn image_with_data_or_file_source_loses_src() {
    let out = run("<img src=\"data:image/png;base64,AAAA\" alt=\"d\"><img src=\"file:///c:/a.png\" alt=\"f\"><img src=\" DATA:image/gif;base64,AA\" alt=\"u\">");
    assert!(!out.contains("src="), "{out}");
    assert!(!out.to_lowercase().contains("data:") && !out.contains("file:"));
    assert!(out.contains("alt=\"d\"") && out.contains("alt=\"f\"") && out.contains("alt=\"u\""));
}

#[test]
fn image_with_https_source_is_kept() {
    let out = run("<img src=\"https://e.com/a.png\" alt=\"h\"><img src=\"HTTP://e.com/b.png\">");
    assert!(out.contains("src=\"https://e.com/a.png\""));
    assert!(out.contains("src=\"HTTP://e.com/b.png\""));
}
