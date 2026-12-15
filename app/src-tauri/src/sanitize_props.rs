//! Property test for the HTML sanitizer.

use super::{parse_html, sanitize};
use markup5ever_rcdom::{Handle, NodeData};
use proptest::prelude::*;

const BANNED: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "form", "link", "meta", "svg",
];

fn banned_tag() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "script", "SCRIPT", "style", "Style", "iframe", "IFrame", "object", "embed", "form",
        "FORM", "link", "meta", "svg", "SVG",
    ])
    .prop_map(String::from)
}

fn plain_tag() -> impl Strategy<Value = String> {
    prop::sample::select(vec!["div", "p", "span", "b", "em", "ul", "li", "blockquote", "DIV"])
        .prop_map(String::from)
}

fn url() -> impl Strategy<Value = String> {
    let prefix = prop::sample::select(vec!["", " ", "\t", "\n", "  \t\n", "\r "]);
    let scheme = prop::sample::select(vec![
        "javascript:", "JaVaScRiPt:", "java\tscript:", "java\nscript:", "data:", "DATA:",
        "vbscript:", "VbScript:", "file:", "FILE:", "http:", "HTTP:", "https:", "HtTpS:",
        "ht\ttps:", "mailto:", "MAILTO:", "ftp:", "", "//",
    ]);
    (prefix, scheme, "[a-z0-9./]{0,12}").prop_map(|(p, s, r)| format!("{p}{s}{r}"))
}

fn attrs() -> impl Strategy<Value = String> {
    let one = prop_oneof![
        prop::sample::select(vec!["onclick", "ONCLICK", "OnLoad", "onerror", "onmouseover"])
            .prop_map(|n| format!(" {n}=\"x()\"")),
        prop::sample::select(vec!["style", "STYLE", "Style"])
            .prop_map(|n| format!(" {n}=\"color:red\"")),
        url().prop_map(|u| format!(" href=\"{u}\"")),
        url().prop_map(|u| format!(" src=\"{u}\"")),
        Just(" id=\"k\"".to_string()),
    ];
    prop::collection::vec(one, 0..4).prop_map(|v| v.concat())
}

fn html() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        "[a-z ]{0,8}".prop_map(String::from),
        (attrs(), "[a-z]{0,5}").prop_map(|(a, t)| format!("<a{a}>{t}</a>")),
        attrs().prop_map(|a| format!("<img{a}>")),
    ];
    leaf.prop_recursive(6, 48, 4, |inner| {
        let kids = prop::collection::vec(inner, 0..4).prop_map(|v| v.concat());
        prop_oneof![
            (banned_tag(), attrs(), kids.clone())
                .prop_map(|(t, a, k)| format!("<{t}{a}>{k}</{t}>")),
            (plain_tag(), attrs(), kids.clone())
                .prop_map(|(t, a, k)| format!("<{t}{a}>{k}</{t}>")),
            (attrs(), kids).prop_map(|(a, k)| format!("<a{a}>{k}</a>")),
        ]
    })
}

/// Independent re-implementation of "what scheme would a browser see".
fn scheme_ok(value: &str, allowed: &[&str]) -> bool {
    let cleaned: String = value.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let cleaned = cleaned.trim_start_matches(|c: char| c.is_whitespace() || c.is_control());
    let lower = cleaned.to_ascii_lowercase();
    allowed.iter().any(|s| lower.starts_with(&format!("{s}:")))
}

fn check(node: &Handle, violations: &mut Vec<String>) {
    if let NodeData::Element { name, attrs, template_contents, .. } = &node.data {
        let tag = String::from(&*name.local).to_ascii_lowercase();
        if BANNED.contains(&tag.as_str()) {
            violations.push(format!("element {tag}"));
        }
        for a in attrs.borrow().iter() {
            let an = String::from(&*a.name.local).to_ascii_lowercase();
            let v: &str = &a.value;
            if an.starts_with("on") || an == "style" {
                violations.push(format!("attribute {an}"));
            }
            if tag == "a" && an == "href" && !scheme_ok(v, &["http", "https", "mailto"]) {
                violations.push(format!("href {v:?}"));
            }
            if tag == "img" && an == "src" && !scheme_ok(v, &["http", "https"]) {
                violations.push(format!("src {v:?}"));
            }
        }
        if let Some(t) = template_contents.borrow().as_ref() {
            check(t, violations);
        }
    }
    for c in node.children.borrow().iter() {
        check(c, violations);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    // Feature: rich-markdown-capture, Property 7: Sanitizer never leaves disallowed elements, attributes or schemes
    /// **Validates: Requirements 9.1, 9.2, 9.3, 9.4**
    #[test]
    fn sanitizer_leaves_nothing_disallowed(src in html()) {
        let mut dom = parse_html(&src);
        sanitize(&mut dom);
        let mut violations = Vec::new();
        check(&dom.document, &mut violations);
        prop_assert!(violations.is_empty(), "{:?} in {}", violations, src);
    }
}
