//! Property 1: conversion is deterministic, plus a no-panic check on arbitrary bytes.

use super::convert::html_to_markdown;
use proptest::prelude::*;

const TAGS: &[&str] = &[
    "h1", "h2", "h3", "h4", "h5", "h6", "p", "div", "span", "ul", "ol", "li", "pre", "code",
    "blockquote", "hr", "br", "strong", "b", "em", "i", "a", "img", "table", "thead", "tbody",
    "tr", "th", "td", "button", "script", "style", "svg", "annotation", "math", "details",
    "summary", "section",
];

const ATTRS: &[&str] = &[
    "href", "src", "alt", "role", "class", "style", "aria-label", "aria-hidden", "hidden",
    "title", "colspan", "rowspan", "onclick", "data-latex", "encoding",
];

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        "[ -~]{0,20}",
        "\\PC{0,12}",
        Just("a|b".to_string()),
        Just("`` ` ``".to_string()),
        Just("1. x\n- y\n# z".to_string()),
    ]
}

fn attr_value() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("https://example.com/a(b)".to_string()),
        Just("javascript:alert(1)".to_string()),
        Just("  JaVa\tScript:x".to_string()),
        Just("data:image/png;base64,AAAA".to_string()),
        Just("display:none".to_string()),
        Just("language-rust".to_string()),
        Just("row".to_string()),
        Just("cell".to_string()),
        Just("Copy".to_string()),
        Just("3".to_string()),
        "[ -~&&[^\"]]{0,12}",
    ]
}

fn element(inner: BoxedStrategy<String>) -> BoxedStrategy<String> {
    (
        proptest::sample::select(TAGS),
        proptest::collection::vec(
            (proptest::sample::select(ATTRS), attr_value()),
            0..3,
        ),
        proptest::collection::vec(inner, 0..4),
        any::<bool>(),
    )
        .prop_map(|(tag, attrs, kids, close)| {
            let mut s = format!("<{tag}");
            for (k, v) in attrs {
                s.push_str(&format!(" {k}=\"{v}\""));
            }
            s.push('>');
            for k in kids {
                s.push_str(&k);
            }
            if close {
                s.push_str(&format!("</{tag}>"));
            }
            s
        })
        .boxed()
}

fn fragment() -> impl Strategy<Value = String> {
    let leaf = text().boxed();
    let node = leaf.prop_recursive(5, 48, 4, element);
    proptest::collection::vec(node, 0..5).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    // Feature: rich-markdown-capture, Property 1: Conversion is deterministic
    // **Validates: Requirements 2.12**
    #[test]
    fn conversion_is_deterministic(html in fragment()) {
        let a = html_to_markdown(&html);
        let b = html_to_markdown(&html);
        prop_assert_eq!(a.as_bytes(), b.as_bytes());
    }

    // **Validates: Requirements 2.14**
    #[test]
    fn never_panics_on_arbitrary_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        let s = String::from_utf8_lossy(&bytes);
        let _ = html_to_markdown(&s);
    }
}
