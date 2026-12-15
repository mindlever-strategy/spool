//! HTML to Markdown conversion: block and inline rules.
//!
//! `html_to_markdown` parses once, runs the chrome pre-pass (hook, task 8.1), sanitizes,
//! then walks the tree. Rules are semantic only: tag names, `role` attributes and `href` /
//! `src` / `alt`. No class names of any tool are read here (Req 2.15) apart from the
//! standard `language-xxx` code class. The walk never drops text: unknown elements recurse
//! into their children.

use super::escape::{escape_markdown_text, fence_for};
use crate::sanitize::{allowed_image_scheme, allowed_link_scheme, parse_html, sanitize};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// Beyond this element depth the converter stops recursing and emits the flat text.
const MAX_DEPTH: usize = 128;

/// Elements that start a new block.
const BLOCK_TAGS: &[&str] = &[
    "html", "body", "p", "div", "section", "article", "main", "header", "footer", "nav",
    "aside", "figure", "figcaption", "details", "summary", "fieldset", "address", "dl", "dt",
    "dd", "table", "thead", "tbody", "tfoot", "tr", "td", "th", "caption", "li", "form",
    "center", "hgroup", "ul", "ol", "pre", "blockquote", "hr", "h1", "h2", "h3", "h4", "h5",
    "h6",
];

/// Inline formatting elements that stay inline even if they wrap block content.
const INLINE_TAGS: &[&str] = &[
    "a", "b", "strong", "i", "em", "code", "img", "br", "u", "s", "del", "ins", "small", "sub",
    "sup", "mark", "abbr", "cite", "kbd", "q", "time", "var", "samp", "tt", "strike", "big",
];

/// Elements whose content is never visible document text.
const SKIPPED_TAGS: &[&str] = &["head", "title", "template"];

struct Block {
    text: String,
    is_list: bool,
}

/// Hook for the chrome-stripping pre-pass of task 8.1. It runs before `sanitize` because it
/// needs inline `style` values. Not implemented yet.
fn chrome_prepass(dom: &mut RcDom) {
    super::chrome::strip_chrome(dom);
}

/// Hook for table conversion of task 7.1. Returns `None` while tables are not implemented,
/// which makes the converter treat the element as a plain container.
fn convert_table_hook(node: &Handle) -> Option<String> {
    super::tables::convert_table(node)
}

/// Converts clipboard HTML to Markdown. Returns an empty string only if the tree has no text.
#[cfg_attr(not(test), allow(dead_code))] // used by tests and fixtures; the app goes through `capture_text`
pub fn html_to_markdown(html: &str) -> String {
    markdown_from_dom(&sanitized_dom(html))
}

/// Stage 1 of the pipeline: parse, chrome pre-pass, sanitize. Split out so the fallback
/// boundary (`fallback::capture_text`) can name the stage that failed.
pub fn sanitized_dom(html: &str) -> RcDom {
    let mut dom = parse_html(html);
    chrome_prepass(&mut dom);
    sanitize(&mut dom);
    dom
}

/// Stage 2 of the pipeline: walk a sanitized tree and emit Markdown.
pub fn markdown_from_dom(dom: &RcDom) -> String {
    let blocks = blocks_of_children(&dom.document, 0, 0);
    let joined: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
    joined.join("\n\n").trim().to_string()
}

// ---------- node helpers ----------

pub(super) fn tag_name(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => {
            let s: &str = &name.local;
            Some(s.to_ascii_lowercase())
        }
        _ => None,
    }
}

pub(super) fn attr(node: &Handle, wanted: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for a in attrs.borrow().iter() {
            let n: &str = &a.name.local;
            if n.eq_ignore_ascii_case(wanted) {
                return Some(a.value.to_string());
            }
        }
    }
    None
}

pub(super) fn role_is(node: &Handle, wanted: &str) -> bool {
    attr(node, "role").is_some_and(|r| r.trim().eq_ignore_ascii_case(wanted))
}

/// All descendant text in document order. `<br>` becomes a line break. Iterative.
fn text_of(node: &Handle) -> String {
    let mut out = String::new();
    let mut stack: Vec<Handle> = vec![node.clone()];
    while let Some(n) = stack.pop() {
        match &n.data {
            NodeData::Text { contents } => out.push_str(&contents.borrow()),
            NodeData::Element { .. } => {
                if tag_name(&n).as_deref() == Some("br") {
                    out.push('\n');
                    continue;
                }
                if tag_name(&n).is_some_and(|t| SKIPPED_TAGS.contains(&t.as_str())) {
                    continue;
                }
                for c in n.children.borrow().iter().rev() {
                    stack.push(c.clone());
                }
            }
            _ => {
                for c in n.children.borrow().iter().rev() {
                    stack.push(c.clone());
                }
            }
        }
    }
    out
}

fn has_block_descendant(node: &Handle) -> bool {
    let mut stack: Vec<Handle> = node.children.borrow().iter().cloned().collect();
    while let Some(n) = stack.pop() {
        if let Some(t) = tag_name(&n) {
            if BLOCK_TAGS.contains(&t.as_str()) {
                return true;
            }
            stack.extend(n.children.borrow().iter().cloned());
        }
    }
    false
}

fn is_container(tag: &str, node: &Handle) -> bool {
    BLOCK_TAGS.contains(&tag)
        || (!INLINE_TAGS.contains(&tag) && has_block_descendant(node))
}

// ---------- inline text ----------

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
        out.push(' ');
    }
}

/// Appends a text run: whitespace collapsed, Markdown control characters escaped.
fn push_text(out: &mut String, raw: &str) {
    if raw.is_empty() {
        return;
    }
    let mut words = raw.split_whitespace().peekable();
    if words.peek().is_none() {
        push_space(out);
        return;
    }
    if raw.starts_with(char::is_whitespace) {
        push_space(out);
    }
    let text = words.collect::<Vec<_>>().join(" ");
    let at_line_start = out.is_empty() || out.ends_with('\n');
    if at_line_start {
        out.push_str(&escape_markdown_text(&text));
    } else {
        // A leading marker character keeps line-start escapes from firing mid-line.
        let escaped = escape_markdown_text(&format!("x{text}"));
        out.push_str(&escaped[1..]);
    }
    if raw.ends_with(char::is_whitespace) {
        push_space(out);
    }
}

fn wrap(out: &mut String, marker: &str, inner: &str) {
    let lead = inner.starts_with(' ');
    let trail = inner.ends_with(' ');
    let t = inner.trim();
    if t.is_empty() {
        if lead || trail {
            push_space(out);
        }
        return;
    }
    if lead {
        push_space(out);
    }
    out.push_str(marker);
    out.push_str(t);
    out.push_str(marker);
    if trail {
        push_space(out);
    }
}

fn encode_url(url: &str) -> String {
    let mut s = String::with_capacity(url.len());
    for c in url.trim().chars() {
        match c {
            ' ' => s.push_str("%20"),
            '(' => s.push_str("%28"),
            ')' => s.push_str("%29"),
            '<' => s.push_str("%3C"),
            '>' => s.push_str("%3E"),
            '\n' | '\r' | '\t' => {}
            c => s.push(c),
        }
    }
    s
}

pub(super) fn inline_children(node: &Handle, depth: usize) -> String {
    let mut out = String::new();
    for c in node.children.borrow().iter() {
        inline_node(c, &mut out, depth);
    }
    out
}

fn inline_node(node: &Handle, out: &mut String, depth: usize) {
    match &node.data {
        NodeData::Text { contents } => push_text(out, &contents.borrow()),
        NodeData::Element { .. } => {
            let tag = tag_name(node).unwrap_or_default();
            if SKIPPED_TAGS.contains(&tag.as_str()) {
                return;
            }
            if depth > MAX_DEPTH {
                push_text(out, &text_of(node));
                return;
            }
            match tag.as_str() {
                "br" => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push_str("  \n");
                    }
                }
                "strong" | "b" => wrap(out, "**", &inline_children(node, depth + 1)),
                "em" | "i" => wrap(out, "*", &inline_children(node, depth + 1)),
                "code" => inline_code(out, node),
                "a" => link(out, node, depth),
                "img" => image(out, node),
                "rc-math" => out.push_str(&attr(node, "data-tex").unwrap_or_default()),
                _ => {
                    let block = BLOCK_TAGS.contains(&tag.as_str());
                    if block {
                        push_space(out);
                    }
                    for c in node.children.borrow().iter() {
                        inline_node(c, out, depth + 1);
                    }
                    if block {
                        push_space(out);
                    }
                }
            }
        }
        _ => {}
    }
}

fn inline_code(out: &mut String, node: &Handle) {
    let text: String = text_of(node)
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    if text.trim().is_empty() {
        push_space(out);
        return;
    }
    let fence = fence_for(&text, true);
    let pad = text.starts_with('`') || text.ends_with('`');
    out.push_str(&fence);
    if pad {
        out.push(' ');
    }
    out.push_str(&text);
    if pad {
        out.push(' ');
    }
    out.push_str(&fence);
}

fn link(out: &mut String, node: &Handle, depth: usize) {
    let inner = inline_children(node, depth + 1);
    let href = attr(node, "href").filter(|h| allowed_link_scheme(h));
    match href {
        Some(url) if !inner.trim().is_empty() => {
            let lead = inner.starts_with(' ');
            let trail = inner.ends_with(' ');
            if lead {
                push_space(out);
            }
            out.push('[');
            out.push_str(inner.trim());
            out.push_str("](");
            out.push_str(&encode_url(&url));
            out.push(')');
            if trail {
                push_space(out);
            }
        }
        _ => {
            if inner.starts_with(' ') {
                push_space(out);
            }
            out.push_str(inner.trim());
            if inner.ends_with(' ') && !inner.trim().is_empty() {
                push_space(out);
            }
        }
    }
}

fn image(out: &mut String, node: &Handle) {
    let alt = attr(node, "alt").unwrap_or_default();
    let alt_flat = alt.split_whitespace().collect::<Vec<_>>().join(" ");
    match attr(node, "src").filter(|s| allowed_image_scheme(s)) {
        Some(src) => {
            out.push_str("![");
            out.push_str(&escape_markdown_text(&alt_flat));
            out.push_str("](");
            out.push_str(&encode_url(&src));
            out.push(')');
        }
        None => {
            if !alt_flat.is_empty() {
                push_text(out, &alt_flat);
            }
        }
    }
}

// ---------- blocks ----------

fn flush(pending: &mut String, out: &mut Vec<Block>) {
    let t = pending.trim();
    if !t.is_empty() {
        out.push(Block { text: t.to_string(), is_list: false });
    }
    pending.clear();
}

fn blocks_of_children(parent: &Handle, list_level: usize, depth: usize) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    if depth > MAX_DEPTH {
        let mut p = String::new();
        push_text(&mut p, &text_of(parent));
        flush(&mut p, &mut out);
        return out;
    }
    let mut pending = String::new();
    for child in parent.children.borrow().iter() {
        match &child.data {
            NodeData::Text { contents } => push_text(&mut pending, &contents.borrow()),
            NodeData::Element { .. } => {
                block_element(child, list_level, depth, &mut pending, &mut out)
            }
            _ => {}
        }
    }
    flush(&mut pending, &mut out);
    out
}

fn block_element(
    node: &Handle,
    list_level: usize,
    depth: usize,
    pending: &mut String,
    out: &mut Vec<Block>,
) {
    let tag = tag_name(node).unwrap_or_default();
    if SKIPPED_TAGS.contains(&tag.as_str()) {
        return;
    }
    match tag.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            flush(pending, out);
            let level = (tag.as_bytes()[1] - b'0') as usize;
            let text = inline_children(node, depth + 1);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                out.push(Block { text: format!("{} {}", "#".repeat(level), text), is_list: false });
            }
        }
        "ul" | "ol" => {
            flush(pending, out);
            if let Some(b) = list_block(node, tag == "ol", list_level, depth) {
                out.push(b);
            }
        }
        "pre" => {
            flush(pending, out);
            if let Some(code) = code_block(node) {
                out.push(Block { text: code, is_list: false });
            }
        }
        "blockquote" => {
            flush(pending, out);
            let inner = blocks_of_children(node, list_level, depth + 1);
            let joined = join_blocks(&inner, "\n\n");
            if !joined.trim().is_empty() {
                let quoted: Vec<String> = joined
                    .lines()
                    .map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") })
                    .collect();
                out.push(Block { text: quoted.join("\n"), is_list: false });
            }
        }
        "hr" => {
            flush(pending, out);
            out.push(Block { text: "---".to_string(), is_list: false });
        }
        _ => {
            let table_like = super::tables::is_table_like(node);
            if table_like {
                flush(pending, out);
                if let Some(t) = convert_table_hook(node) {
                    out.push(Block { text: t, is_list: false });
                    return;
                }
                out.extend(blocks_of_children(node, list_level, depth + 1));
            } else if role_is(node, "list") {
                flush(pending, out);
                if let Some(b) = list_block(node, false, list_level, depth) {
                    out.push(b);
                }
            } else if is_container(&tag, node) {
                flush(pending, out);
                out.extend(blocks_of_children(node, list_level, depth + 1));
            } else {
                inline_node(node, pending, depth + 1);
            }
        }
    }
}

fn join_blocks(blocks: &[Block], sep: &str) -> String {
    let mut s = String::new();
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            s.push_str(if b.is_list { "\n" } else { sep });
        }
        s.push_str(&b.text);
    }
    s
}

fn list_block(node: &Handle, ordered: bool, list_level: usize, depth: usize) -> Option<Block> {
    let level = list_level + 1;
    let mut items: Vec<String> = Vec::new();
    for child in node.children.borrow().iter() {
        let mut pending = String::new();
        let mut blocks: Vec<Block> = Vec::new();
        match &child.data {
            NodeData::Text { contents } => push_text(&mut pending, &contents.borrow()),
            NodeData::Element { .. } => {
                let tag = tag_name(child).unwrap_or_default();
                if tag == "li" || role_is(child, "listitem") {
                    blocks = blocks_of_children(child, level, depth + 1);
                } else {
                    block_element(child, level, depth + 1, &mut pending, &mut blocks);
                }
            }
            _ => {}
        }
        flush(&mut pending, &mut blocks);
        if blocks.is_empty() {
            continue;
        }
        let body = join_blocks(&blocks, "\n\n");
        let marker = if ordered { format!("{}. ", items.len() + 1) } else { "- ".to_string() };
        // Continuation lines (nested lists, later paragraphs) line up with the item's content
        // column, so CommonMark keeps them inside the item: two spaces after "- ", three after
        // "1. ", four after "10. ". Past six levels nesting is flattened.
        let indent = if level < 6 { " ".repeat(marker.len()) } else { String::new() };
        let mut text = String::new();
        for (i, line) in body.lines().enumerate() {
            if i == 0 {
                text.push_str(&marker);
                text.push_str(line);
            } else {
                text.push('\n');
                if !line.is_empty() {
                    text.push_str(&indent);
                    text.push_str(line);
                }
            }
        }
        items.push(text);
    }
    if items.is_empty() {
        None
    } else {
        Some(Block { text: items.join("\n"), is_list: true })
    }
}

fn language_of(node: &Handle) -> Option<String> {
    let mut candidates: Vec<Handle> = vec![node.clone()];
    candidates.extend(
        node.children
            .borrow()
            .iter()
            .filter(|c| tag_name(c).as_deref() == Some("code"))
            .cloned(),
    );
    for c in candidates.iter().rev() {
        if let Some(class) = attr(c, "class") {
            for token in class.split_whitespace() {
                let lower = token.to_ascii_lowercase();
                let lang = lower
                    .strip_prefix("language-")
                    .or_else(|| lower.strip_prefix("lang-"));
                if let Some(l) = lang {
                    let clean: String = l
                        .chars()
                        .filter(|ch| ch.is_ascii_alphanumeric() || "_+#.-".contains(*ch))
                        .collect();
                    if !clean.is_empty() {
                        return Some(clean);
                    }
                }
            }
        }
    }
    None
}

fn code_block(node: &Handle) -> Option<String> {
    let raw = text_of(node).replace("\r\n", "\n").replace('\r', "\n");
    let text = raw.trim_start_matches('\n').trim_end();
    if text.trim().is_empty() {
        return None;
    }
    let fence = fence_for(text, false);
    let lang = language_of(node).unwrap_or_default();
    Some(format!("{fence}{lang}\n{text}\n{fence}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(html: &str) -> String {
        html_to_markdown(html)
    }

    #[test]
    fn headings_one_to_six() {
        let html: String = (1..=6).map(|n| format!("<h{n}>H{n}</h{n}>")).collect();
        assert_eq!(md(&html), "# H1\n\n## H2\n\n### H3\n\n#### H4\n\n##### H5\n\n###### H6");
    }

    #[test]
    fn bold_and_italic() {
        assert_eq!(md("<p>a <b>b</b> and <i>c</i> <strong>d</strong><em>e</em></p>"), "a **b** and *c* **d***e*");
    }

    #[test]
    fn ordered_list_starts_at_one() {
        assert_eq!(md("<ol start=5><li>a</li><li>b</li><li>c</li></ol>"), "1. a\n2. b\n3. c");
    }

    #[test]
    fn unordered_list_and_nesting() {
        assert_eq!(
            md("<ul><li>a<ul><li>b<ol><li>c</li></ol></li></ul></li><li>d</li></ul>"),
            "- a\n  - b\n    1. c\n- d"
        );
    }

    #[test]
    fn nesting_stops_indenting_after_six_levels() {
        let mut html = String::new();
        for c in 'a'..='g' {
            html.push_str(&format!("<ul><li>{c}"));
        }
        for _ in 0..7 {
            html.push_str("</li></ul>");
        }
        let out = md(&html);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[1], "  - b");
        assert_eq!(lines[5], "          - f");
        assert_eq!(lines[6], "          - g");
    }

    #[test]
    fn aria_list() {
        assert_eq!(
            md("<div role=\"list\"><div role=\"listitem\">a</div><div role=\"listitem\">b</div></div>"),
            "- a\n- b"
        );
    }

    #[test]
    fn code_block_keeps_text_indent_and_language() {
        let out = md("<pre><code class=\"language-python\">def f():\n    return 1\n</code></pre>");
        assert_eq!(out, "```python\ndef f():\n    return 1\n```");
    }

    #[test]
    fn code_block_fence_exceeds_backtick_runs() {
        let out = md("<pre><code>a ``` b</code></pre>");
        assert_eq!(out, "````\na ``` b\n````");
    }

    #[test]
    fn inline_code_fence_and_no_escaping() {
        assert_eq!(md("<p><code>a*b</code></p>"), "`a*b`");
        assert_eq!(md("<p><code>a``b</code></p>"), "```a``b```");
        assert_eq!(md("<p><code>`x</code></p>"), "`` `x ``");
    }

    #[test]
    fn nested_blockquote() {
        assert_eq!(
            md("<blockquote>a<blockquote>b</blockquote></blockquote>"),
            "> a\n>\n> > b"
        );
    }

    #[test]
    fn hr_has_blank_lines_around() {
        assert_eq!(md("<p>a</p><hr><p>b</p>"), "a\n\n---\n\nb");
    }

    #[test]
    fn links_by_scheme() {
        assert_eq!(md("<a href=\"https://e.com/x\">t</a>"), "[t](https://e.com/x)");
        assert_eq!(md("<a href=\"mailto:a@b.c\">m</a>"), "[m](mailto:a@b.c)");
        assert_eq!(md("<p>x <a href=\"javascript:alert(1)\">click</a> y</p>"), "x click y");
        assert_eq!(md("<a href=\"/rel\">rel</a>"), "rel");
        assert_eq!(md("<a href=\"https://e.com/a b(c)\">t</a>"), "[t](https://e.com/a%20b%28c%29)");
    }

    #[test]
    fn images() {
        assert_eq!(md("<img src=\"https://e.com/a.png\" alt=\"cat\">"), "![cat](https://e.com/a.png)");
        assert_eq!(md("<p>see <img src=\"data:image/png;base64,AAAA\" alt=\"cat\"></p>"), "see cat");
        assert_eq!(md("<img src=\"file:///c/a.png\">"), "");
    }

    #[test]
    fn escapes_control_characters() {
        assert_eq!(md("<p>1. *x* _y_ [z] #h</p>"), "1\\. \\*x\\* \\_y\\_ \\[z\\] \\#h");
        assert_eq!(md("<p>a</p><p>- b</p>"), "a\n\n\\- b");
        assert_eq!(md("<p><b>a</b>-b</p>"), "**a**-b");
    }

    #[test]
    fn line_break_becomes_hard_break() {
        assert_eq!(md("<p>a<br>b</p>"), "a  \nb");
    }

    #[test]
    fn malformed_html_keeps_all_text() {
        let out = md("<div>one<p>two<b>three<i>four");
        for w in ["one", "two", "three", "four"] {
            assert!(out.contains(w), "{w} missing from {out}");
        }
        let out = md("plain <b>bold text outside</b> tail</p></div></span>");
        assert!(out.contains("plain") && out.contains("bold text outside") && out.contains("tail"));
        let out = md("<custom-el>kept<other>too</other></custom-el><span>x<div>y</div></span>");
        for w in ["kept", "too", "x", "y"] {
            assert!(out.contains(w), "{w} missing from {out}");
        }
    }

    #[test]
    fn junk_input_does_not_panic() {
        let _ = md("");
        let _ = md("<<<>>>&&&;<!--");
        let _ = md("<ul><li><ol><li></ul></ol><pre><h1><table><td>");
        let deep = "<div>".repeat(5000) + "deep text";
        assert!(md(&deep).contains("deep text"));
        let deep_inline = "<b>".repeat(3000) + "deep bold";
        assert!(md(&deep_inline).contains("deep bold"));
        let _ = md(&String::from_utf8_lossy(&[0xff, 0xfe, b'<', 0x00, b'a', 0xc3]));
    }

    #[test]
    fn dangerous_content_is_dropped_but_text_stays() {
        let out = md("<p onclick=\"x()\">hi<script>alert(1)</script></p>");
        assert_eq!(out, "hi");
    }
}
