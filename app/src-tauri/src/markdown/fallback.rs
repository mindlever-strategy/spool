//! The plain-text fallback decision tree of Requirement 8.
//!
//! `capture_text` is the single boundary between clipboard (or drop) data and the item text.
//! It never logs: the caller writes `failed_component` to `debug.log` as one line holding only
//! the component name (Req 8.2, 9.13).
//!
//! `catch_unwind` is the last-resort guard named in the design. Release builds use
//! `panic = "abort"` (a recorded hardening decision), so there it cannot catch anything; the
//! converter is property-tested never to panic, and the guard does its job in dev and tests.

use super::convert::{markdown_from_dom, sanitized_dom};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// HTML above this size is not sanitized or converted (Req 8.4).
pub const MAX_HTML_BYTES: usize = 5_242_880;

/// Component names written to `debug.log`. Nothing else is ever reported.
pub const COMPONENT_SANITIZE: &str = "sanitize";
pub const COMPONENT_MARKDOWN: &str = "markdown";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedText {
    pub text: String,
    /// True when the item text is the plain text because rich content was missing or
    /// unusable. Drives the "Saved as plain text" notice (Req 8.6). Never set for an empty
    /// result (Req 8.5, 8.9).
    pub plain_text_fallback: bool,
    /// Set when the sanitizer or the converter failed; the caller logs it.
    pub failed_component: Option<&'static str>,
}

impl ConvertedText {
    fn plain(plain: &str, failed: Option<&'static str>) -> Self {
        // Whitespace-only plain text is kept byte for byte but never shows the notice.
        let usable = !plain.trim().is_empty();
        ConvertedText { text: plain.to_string(), plain_text_fallback: usable, failed_component: failed }
    }

    /// HTML was present but unusable. Blank plain text gives an empty field (Req 8.9).
    fn unusable_html(plain: &str, failed: Option<&'static str>) -> Self {
        if plain.trim().is_empty() {
            return ConvertedText { text: String::new(), plain_text_fallback: false, failed_component: failed };
        }
        Self::plain(plain, failed)
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only failure injection: makes the named stage panic.
    pub(crate) static FAIL_STAGE: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

fn injected_failure(_stage: &'static str) {
    #[cfg(test)]
    if FAIL_STAGE.with(|f| f.get()) == Some(_stage) {
        panic!("injected failure");
    }
}

/// Decides the item text from optional HTML and the plain text (Req 2.19, 8.1-8.9).
pub fn capture_text(html: Option<&str>, plain: &str) -> ConvertedText {
    let Some(html) = html else {
        // Req 8.1, 8.7: no HTML, keep every character, Markdown syntax included.
        return ConvertedText::plain(plain, None);
    };
    if html.len() > MAX_HTML_BYTES {
        return ConvertedText::unusable_html(plain, None); // Req 8.4
    }
    let dom = match catch_unwind(AssertUnwindSafe(|| {
        injected_failure(COMPONENT_SANITIZE);
        sanitized_dom(html)
    })) {
        Ok(d) => d,
        Err(_) => return ConvertedText::unusable_html(plain, Some(COMPONENT_SANITIZE)),
    };
    let markdown = match catch_unwind(AssertUnwindSafe(|| {
        injected_failure(COMPONENT_MARKDOWN);
        markdown_from_dom(&dom)
    })) {
        Ok(m) => m,
        Err(_) => return ConvertedText::unusable_html(plain, Some(COMPONENT_MARKDOWN)),
    };
    if markdown.trim().is_empty() {
        // Req 8.3 and 8.9: blank Markdown uses the plain text; both blank gives an empty
        // field with no notice.
        return ConvertedText::unusable_html(plain, None);
    }
    ConvertedText { text: markdown, plain_text_fallback: false, failed_component: None }
}
