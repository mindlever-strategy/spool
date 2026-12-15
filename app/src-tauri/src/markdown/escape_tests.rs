//! Property tests for code fences and Markdown escaping.

use super::escape::{escape_markdown_text, fence_for};
use proptest::prelude::*;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

fn longest_backtick_run(s: &str) -> usize {
    s.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// Extracts the plain text of a parsed document, joining paragraphs with a blank line.
/// Returns `None` when the parse contains anything other than paragraph text,
/// which would mean some character was still interpreted as Markdown syntax.
fn plain_text(md: &str) -> Option<String> {
    let mut out = String::new();
    let mut paragraphs = 0;
    for ev in Parser::new(md) {
        match ev {
            Event::Start(Tag::Paragraph) => paragraphs += 1,
            Event::End(TagEnd::Paragraph) => {}
            Event::Text(t) => out.push_str(&t),
            Event::SoftBreak => out.push('\n'),
            _ => return None,
        }
    }
    (paragraphs == 1).then_some(out)
}

/// A single non-blank line without leading or trailing whitespace, built from
/// Markdown control characters, digits, letters and inner spaces.
fn line_strategy() -> impl Strategy<Value = String> {
    let ch = prop::sample::select(vec![
        'a', 'b', 'Z', '1', '2', '0', '.', '-', '+', '#', '>', '*', '_', '`', '[', ']', '\\', ' ',
    ]);
    prop::collection::vec(ch, 1..12)
        .prop_map(|v| v.into_iter().collect::<String>())
        .prop_map(|s| s.trim().to_string())
        .prop_filter("non-empty", |s| !s.is_empty())
}

fn text_strategy() -> impl Strategy<Value = String> {
    prop::collection::vec(line_strategy(), 1..5).prop_map(|lines| lines.join("\n"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    // Feature: rich-markdown-capture, Property 5: Code fence length exceeds the longest backtick run
    // **Validates: Requirements 2.8**
    #[test]
    fn fence_exceeds_longest_backtick_run(code in "[a-z`\n ]{0,40}") {
        let longest = longest_backtick_run(&code);
        let block = fence_for(&code, false);
        prop_assert!(block.chars().all(|c| c == '`'));
        prop_assert!(block.len() >= 3);
        prop_assert!(block.len() > longest);
        let inline = fence_for(&code, true);
        prop_assert!(inline.chars().all(|c| c == '`'));
        prop_assert!(inline.len() > longest);
    }

    // Feature: rich-markdown-capture, Property 6: Markdown control-character escaping round-trips to the original text
    // **Validates: Requirements 2.11**
    #[test]
    fn escaping_round_trips_through_markdown_parser(text in text_strategy()) {
        let escaped = escape_markdown_text(&text);
        let parsed = plain_text(&escaped);
        prop_assert_eq!(parsed, Some(text), "escaped: {:?}", escaped);
    }
}

#[test]
fn line_leading_markers_round_trip() {
    for text in ["1. a", "- a", "+ a", "# a", "> a", "x\n2. b\n- c\n+ d\n# e\n> f"] {
        let escaped = escape_markdown_text(text);
        assert_eq!(plain_text(&escaped).as_deref(), Some(text), "escaped: {escaped:?}");
    }
}
