//! Unit tests for the HTML to Markdown converter rules (Req 2.1 to 2.11, 2.14, 4.17, 9.8).

use super::convert::html_to_markdown as md;

#[test]
fn each_heading_level_maps_to_its_hashes() {
    for n in 1..=6usize {
        assert_eq!(md(&format!("<h{n}>Title {n}</h{n}>")), format!("{} Title {n}", "#".repeat(n)));
    }
}

#[test]
fn heading_with_inline_markup_stays_on_one_line() {
    assert_eq!(md("<h2>a <b>b</b>\n c</h2>"), "## a **b** c");
}

#[test]
fn ordered_list_restarts_at_one_for_each_list() {
    assert_eq!(md("<ol start=\"7\"><li>a</li><li>b</li></ol><p>x</p><ol><li>c</li></ol>"), "1. a\n2. b\n\nx\n\n1. c");
}

#[test]
fn nested_ordered_list_restarts_at_one() {
    assert_eq!(
        md("<ol><li>a<ol><li>b</li><li>c</li></ol></li><li>d<ol><li>e</li></ol></li></ol>"),
        "1. a\n   1. b\n   2. c\n2. d\n   1. e"
    );
}

/// Nested lists must parse as nested in CommonMark, so continuation lines line up with the
/// parent item's content column ("- " is 2 wide, "1. " is 3 wide).
#[test]
fn nested_lists_parse_as_nested_in_commonmark() {
    use pulldown_cmark::{Event, Parser, Tag};
    let max_depth = |src: &str| {
        let (mut depth, mut max) = (0usize, 0usize);
        for ev in Parser::new(src) {
            match ev {
                Event::Start(Tag::List(_)) => {
                    depth += 1;
                    max = max.max(depth);
                }
                Event::End(_) if depth > 0 => {}
                _ => {}
            }
            if let Event::End(pulldown_cmark::TagEnd::List(_)) = ev {
                depth -= 1;
            }
        }
        max
    };
    for html in [
        "<ol><li>a<ol><li>b</li></ol></li></ol>",
        "<ol><li>a<ul><li>b</li></ul></li></ol>",
        "<ul><li>a<ol><li>b</li></ol></li></ul>",
        "<ol><li>a</li><li>b</li><li>c</li><li>d</li><li>e</li><li>f</li><li>g</li><li>h</li><li>i</li><li>j<ul><li>k</li></ul></li></ol>",
    ] {
        let out = md(html);
        assert_eq!(max_depth(&out), 2, "{html}\n{out}");
    }
}

#[test]
fn six_levels_of_nesting_indent_two_spaces_each() {
    let mut html = String::new();
    for c in 'a'..='f' {
        html.push_str(&format!("<ul><li>{c}"));
    }
    for _ in 0..6 {
        html.push_str("</li></ul>");
    }
    let out = md(&html);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 6);
    for (i, line) in lines.iter().enumerate() {
        let expected = format!("{}- {}", "  ".repeat(i), (b'a' + i as u8) as char);
        assert_eq!(*line, expected);
    }
}

#[test]
fn list_item_with_two_paragraphs_indents_continuation() {
    assert_eq!(md("<ul><li><p>a</p><p>b</p></li></ul>"), "- a\n\n  b");
}

#[test]
fn javascript_link_keeps_text_and_drops_target() {
    let out = md("<p><a href=\"javascript:alert(1)\">click me</a></p>");
    assert_eq!(out, "click me");
    assert!(!out.contains("javascript"));
    let out = md("<a href=\" JavaScript:void(0)\"><b>bold</b> link</a>");
    assert!(out.contains("bold") && out.contains("link") && !out.to_lowercase().contains("javascript"));
}

#[test]
fn https_link_is_kept() {
    assert_eq!(md("<p>go <a href=\"https://example.com/a\">here</a>.</p>"), "go [here](https://example.com/a).");
}

#[test]
fn backticks_in_inline_code_widen_the_fence() {
    assert_eq!(md("<p><code>a`b</code></p>"), "``a`b``");
    assert_eq!(md("<p><code>a``b`c</code></p>"), "```a``b`c```");
}

#[test]
fn backticks_in_code_block_widen_the_fence() {
    assert_eq!(md("<pre>x\n```\ny</pre>"), "````\nx\n```\ny\n````");
    assert_eq!(md("<pre>plain</pre>"), "```\nplain\n```");
}

#[test]
fn nested_blockquote_prefixes_each_level() {
    assert_eq!(
        md("<blockquote>a<blockquote>b<blockquote>c</blockquote></blockquote></blockquote>"),
        "> a\n>\n> > b\n> >\n> > > c"
    );
}

#[test]
fn hr_is_surrounded_by_blank_lines() {
    assert_eq!(md("a<hr>b"), "a\n\n---\n\nb");
    assert_eq!(md("<p>a</p><hr><hr><p>b</p>"), "a\n\n---\n\n---\n\nb");
}

#[test]
fn image_alt_text_is_kept_with_remote_source() {
    assert_eq!(md("<img src=\"https://e.com/a.png\" alt=\"a  cat\n photo\">"), "![a cat photo](https://e.com/a.png)");
}

#[test]
fn remote_image_without_alt_is_kept() {
    assert_eq!(md("<img src=\"https://e.com/a.png\">"), "![](https://e.com/a.png)");
}

#[test]
fn image_with_dropped_source_becomes_alt_text() {
    assert_eq!(md("<p>see <img src=\"javascript:x\" alt=\"logo\"> now</p>"), "see logo now");
    assert_eq!(md("<p>see <img src=\"data:image/png;base64,AAAA\" alt=\"logo\"> now</p>"), "see logo now");
    assert_eq!(md("<img src=\"file:///c/a.png\" alt=\"local\">"), "local");
    assert_eq!(md("<img alt=\"nosrc\">"), "nosrc");
}

#[test]
fn image_with_dropped_source_and_no_alt_adds_nothing() {
    assert_eq!(md("<p>a<img src=\"file:///x.png\">b</p>"), "ab");
}

#[test]
fn unclosed_tags_keep_all_text() {
    let out = md("<div>one<p>two<ul><li>three<li>four<b>five");
    for w in ["one", "two", "three", "four", "five"] {
        assert!(out.contains(w), "{w} missing from {out}");
    }
}

#[test]
fn text_outside_any_element_is_kept() {
    assert_eq!(md("just text"), "just text");
    let out = md("before<p>mid</p>after");
    assert_eq!(out, "before\n\nmid\n\nafter");
}

#[test]
fn stray_closing_tags_keep_text() {
    let out = md("a</div>b</p></b>c</li></ul>d");
    for w in ["a", "b", "c", "d"] {
        assert!(out.contains(w), "{w} missing from {out}");
    }
}

#[test]
fn unknown_elements_keep_their_text() {
    let out = md("<widget>alpha<gizmo>beta</gizmo></widget>");
    assert!(out.contains("alpha") && out.contains("beta"), "{out}");
}

#[test]
fn text_in_mismatched_inline_nesting_is_kept() {
    let out = md("<b>one<i>two</b>three</i>four");
    for w in ["one", "two", "three", "four"] {
        assert!(out.contains(w), "{w} missing from {out}");
    }
}
