//! Property and unit tests for the plain-text fallback decision tree (`capture_text`).

use super::fallback::{
    capture_text, ConvertedText, COMPONENT_MARKDOWN, COMPONENT_SANITIZE, FAIL_STAGE, MAX_HTML_BYTES,
};
use proptest::prelude::*;
use std::sync::OnceLock;

/// Over-size HTML, generated once and reused across cases.
fn huge_html() -> &'static str {
    static HUGE: OnceLock<String> = OnceLock::new();
    HUGE.get_or_init(|| {
        let mut s = String::with_capacity(MAX_HTML_BYTES + 64);
        s.push_str("<p>");
        while s.len() <= MAX_HTML_BYTES {
            s.push_str("big ");
        }
        s.push_str("</p>");
        s
    })
}

fn with_failure<T>(stage: &'static str, f: impl FnOnce() -> T) -> T {
    // The injected panic prints "injected failure" to the test output; that is expected.
    FAIL_STAGE.with(|c| c.set(Some(stage)));
    let out = f();
    FAIL_STAGE.with(|c| c.set(None));
    out
}

/// Plain text with leading and trailing whitespace, line breaks, Markdown syntax and
/// multi-byte characters, always holding at least one non-whitespace character.
fn plain_text() -> impl Strategy<Value = String> {
    (
        "[ \t\n]{0,3}",
        proptest::collection::vec(
            prop_oneof![
                Just("# ".to_string()),
                Just("- ".to_string()),
                Just("1. ".to_string()),
                Just("**".to_string()),
                Just("`".to_string()),
                Just("> ".to_string()),
                Just("|".to_string()),
                Just("\r\n".to_string()),
                Just("\n".to_string()),
                Just("日本語".to_string()),
                Just("émoji 🙂".to_string()),
                "[a-zA-Z0-9 ]{1,10}",
            ],
            0..10,
        ),
        "[a-z]",
        "[ \t\n]{0,3}",
    )
        .prop_map(|(lead, parts, anchor, trail)| format!("{lead}{anchor}{}{trail}", parts.concat()))
}

fn assert_fallback(out: &ConvertedText, plain: &str) {
    assert_eq!(out.text, plain, "plain text must be kept byte for byte");
    assert!(out.plain_text_fallback);
}

// Feature: rich-markdown-capture, Property 4: Plain-text fallback preserves text exactly
// **Validates: Requirements 8.1, 8.2, 8.3, 8.4, 8.7**
proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn plain_text_is_preserved_for_every_fallback_trigger(plain in plain_text()) {
        // No HTML (Req 8.1, 8.7).
        assert_fallback(&capture_text(None, &plain), &plain);
        // Over-size HTML (Req 8.4).
        let out = capture_text(Some(huge_html()), &plain);
        assert_fallback(&out, &plain);
        prop_assert_eq!(out.failed_component, None);
        // Converter failures (Req 8.2).
        for stage in [COMPONENT_SANITIZE, COMPONENT_MARKDOWN] {
            let out = with_failure(stage, || capture_text(Some("<p><b>rich</b></p>"), &plain));
            assert_fallback(&out, &plain);
            prop_assert_eq!(out.failed_component, Some(stage));
        }
        // HTML that converts to blank Markdown (Req 8.3).
        for blank in ["", "   ", "<div> </div>", "<script>x()</script>", "<button>Copy</button>"] {
            let out = capture_text(Some(blank), &plain);
            assert_fallback(&out, &plain);
        }
    }
}

#[test]
fn usable_html_is_converted_without_the_notice() {
    let out = capture_text(Some("<h2>Title</h2><ul><li>one</li></ul>"), "Title\none");
    assert_eq!(out.text, "## Title\n\n- one");
    assert!(!out.plain_text_fallback);
    assert_eq!(out.failed_component, None);
}

#[test]
fn exactly_the_size_limit_is_still_converted() {
    let mut html = String::from("<p>");
    while html.len() < MAX_HTML_BYTES - 4 {
        html.push('a');
    }
    html.push_str("</p>");
    assert_eq!(html.len(), MAX_HTML_BYTES);
    let out = capture_text(Some(&html), "plain");
    assert!(!out.plain_text_fallback);
    assert!(out.text.starts_with("aaa"));
}

#[test]
fn blank_plain_with_unusable_html_is_empty_without_notice() {
    for plain in ["", "  ", "\n\t"] {
        for html in ["", "<div></div>", "<style>p{}</style>"] {
            let out = capture_text(Some(html), plain);
            assert_eq!(out, ConvertedText { text: String::new(), plain_text_fallback: false, failed_component: None });
        }
        let out = capture_text(Some(huge_html()), plain);
        assert_eq!(out.text, "");
        assert!(!out.plain_text_fallback);
        let out = with_failure(COMPONENT_MARKDOWN, || capture_text(Some("<p>x</p>"), plain));
        assert_eq!(out.text, "");
        assert!(!out.plain_text_fallback);
        assert_eq!(out.failed_component, Some(COMPONENT_MARKDOWN));
    }
}

#[test]
fn no_html_and_blank_plain_keeps_the_text_without_notice() {
    // Req 8.5: an empty clipboard opens an empty popup with no notice.
    let out = capture_text(None, "");
    assert_eq!(out.text, "");
    assert!(!out.plain_text_fallback);
    let out = capture_text(None, " \n");
    assert_eq!(out.text, " \n");
    assert!(!out.plain_text_fallback);
}

#[test]
fn failed_component_names_are_only_the_two_allowed_and_hold_no_input() {
    let secret = "TOP-SECRET-INPUT";
    let html = format!("<p>{secret}</p>");
    for stage in [COMPONENT_SANITIZE, COMPONENT_MARKDOWN] {
        let out = with_failure(stage, || capture_text(Some(&html), secret));
        let name = out.failed_component.expect("failure is reported");
        assert!(name == "sanitize" || name == "markdown");
        assert!(!name.contains(secret));
    }
}
