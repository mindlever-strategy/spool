//! HTML sanitizer. Works on an `RcDom` produced by `parse_html`, as a tree walk (no regexes).
//!
//! Removes disallowed elements with their subtrees, strips `on*` and `style` attributes,
//! and drops `href` / `src` values whose scheme is not allowed. It never panics on
//! malformed input and uses an explicit work list so deeply nested input cannot overflow
//! the stack.
#![allow(dead_code)]

use html5ever::tendril::TendrilSink;
use html5ever::{parse_document, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

#[cfg(test)]
#[path = "sanitize_props.rs"]
mod sanitize_props;
#[cfg(test)]
#[path = "sanitize_tests.rs"]
mod sanitize_tests;

/// Elements removed together with everything inside them, at any depth.
const DISALLOWED_ELEMENTS: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "form", "link", "meta", "svg",
];

/// Parses an HTML string into a DOM (lossless for any input; html5ever never fails).
pub fn parse_html(html: &str) -> RcDom {
    parse_document(RcDom::default(), ParseOpts::default()).one(html)
}

/// Removes characters browsers ignore inside a URL scheme and leading whitespace/controls.
fn normalized_url(url: &str) -> String {
    url.chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .trim_start_matches(|c: char| c.is_whitespace() || c.is_control())
        .to_string()
}

/// The lowercase scheme of `url`, or `None` for a relative reference.
fn scheme_of(url: &str) -> Option<String> {
    let url = normalized_url(url);
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    if scheme.is_empty() || scheme.contains(['/', '?', '#']) {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

/// `http`, `https` and `mailto` links are allowed. Everything else, including relative
/// references, is not.
pub fn allowed_link_scheme(url: &str) -> bool {
    matches!(scheme_of(url).as_deref(), Some("http" | "https" | "mailto"))
}

/// Only `http` and `https` image sources are allowed.
pub fn allowed_image_scheme(url: &str) -> bool {
    matches!(scheme_of(url).as_deref(), Some("http" | "https"))
}

fn is_disallowed_element(node: &Handle) -> bool {
    match &node.data {
        NodeData::Element { name, .. } => {
            let local: &str = &name.local;
            DISALLOWED_ELEMENTS
                .iter()
                .any(|d| local.eq_ignore_ascii_case(d))
        }
        _ => false,
    }
}

fn clean_attributes(node: &Handle) {
    if let NodeData::Element { name, attrs, .. } = &node.data {
        let tag = String::from(&*name.local).to_ascii_lowercase();
        attrs.borrow_mut().retain(|a| {
            let attr = String::from(&*a.name.local).to_ascii_lowercase();
            if attr.starts_with("on") || attr == "style" {
                return false;
            }
            if tag == "a" && attr == "href" && !allowed_link_scheme(&a.value) {
                return false;
            }
            if tag == "img" && attr == "src" && !allowed_image_scheme(&a.value) {
                return false;
            }
            true
        });
    }
}

/// Sanitizes the whole document in place.
pub fn sanitize(dom: &mut RcDom) {
    let mut work: Vec<Handle> = vec![dom.document.clone()];
    while let Some(node) = work.pop() {
        {
            let mut children = node.children.borrow_mut();
            children.retain(|c| !is_disallowed_element(c));
            work.extend(children.iter().cloned());
        }
        if let NodeData::Element { template_contents, .. } = &node.data {
            if let Some(contents) = template_contents.borrow().as_ref() {
                work.push(contents.clone());
            }
        }
        clean_attributes(&node);
    }
}

#[cfg(test)]
mod unit_tests {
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
    fn removes_disallowed_elements_with_subtrees() {
        let out = run("<p>a<script>alert(1)</script><div><iframe src=x>t</iframe><svg><text>s</text></svg></div>b</p>\
                       <style>p{}</style><form><input></form><object></object><embed><link><meta>");
        for tag in ["script", "iframe", "svg", "style", "form", "object", "embed", "<link", "<meta"] {
            assert!(!out.contains(tag), "{tag} left in {out}");
        }
        assert!(!out.contains("alert") && !out.contains("s</text>"));
        assert!(out.contains('a') && out.contains('b'));
    }

    #[test]
    fn removes_event_and_style_attributes() {
        let out = run(r#"<p ONCLICK="x()" onload="y()" style="color:red" id="k">t</p>"#);
        assert!(!out.to_lowercase().contains("onclick"));
        assert!(!out.contains("onload") && !out.contains("style="));
        assert!(out.contains("id=\"k\"") && out.contains('t'));
    }

    #[test]
    fn javascript_link_loses_href_keeps_text() {
        let out = run("<a href=\" \tJaVa\tScRiPt:alert(1)\">click</a><a href=\"https://e.com\">ok</a>");
        assert!(!out.to_lowercase().contains("javascript"));
        assert!(out.contains("click"));
        assert!(out.contains("href=\"https://e.com\""));
    }

    #[test]
    fn image_source_schemes() {
        let out = run("<img src=\"data:image/png;base64,AAAA\" alt=\"d\"><img src=\"https://e.com/a.png\" alt=\"h\">");
        assert!(!out.contains("data:"));
        assert!(out.contains("https://e.com/a.png"));
    }

    #[test]
    fn scheme_checks() {
        assert!(allowed_link_scheme("mailto:a@b.c"));
        assert!(allowed_link_scheme("  HTTP://x"));
        assert!(!allowed_link_scheme("vbscript:x"));
        assert!(!allowed_link_scheme("file:///c"));
        assert!(!allowed_image_scheme("mailto:a@b.c"));
        assert!(!allowed_link_scheme("/relative"));
    }
}
