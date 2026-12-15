//! Chrome pre-pass: removes AI-tool interface debris before sanitizing and conversion.
//!
//! Runs before `sanitize` so inline `style` values are still readable. Everything here is
//! driven by semantic HTML, ARIA attributes and inline style. No class name of any tool and
//! no source name is ever read (Req 2.15, 14.5). The only class this pass touches is the
//! standard `language-xxx` class it writes for the converter's code language lookup.
//!
//! Math becomes a private `rc-math` element carrying the finished `$...$` or `$$...$$`
//! string in `data-tex`, which the converter emits verbatim (so TeX is not escaped).

use super::convert::{attr, tag_name};
use crate::sanitize::parse_html;
use html5ever::tendril::StrTendril;
use html5ever::{ns, Attribute, LocalName, QualName};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::rc::Rc;

const BUTTON_NAMES: &[&str] = &[
    "copy", "copy code", "copy to clipboard", "copy message", "copy response", "copied",
    "regenerate", "regenerate response", "regenerate message", "retry",
    "good response", "bad response", "good", "bad", "like", "dislike",
    "thumbs up", "thumbs down", "read aloud", "listen", "share", "share message",
];

const THINKING_PREFIXES: &[&str] =
    &["thinking", "thought for", "thoughts", "reasoning", "reasoned for", "show thinking"];

const LANGUAGES: &[&str] = &[
    "python", "javascript", "js", "typescript", "ts", "jsx", "tsx", "rust", "go", "java", "c",
    "cpp", "c++", "csharp", "c#", "ruby", "php", "swift", "kotlin", "bash", "shell", "sh", "zsh",
    "powershell", "sql", "html", "css", "scss", "json", "yaml", "yml", "toml", "xml", "markdown",
    "md", "diff", "lua", "r", "scala", "perl", "dart", "ini", "dockerfile", "makefile",
    "graphql", "latex", "haskell", "elixir", "text", "plaintext",
];

const MAX_BAR_LEN: usize = 30;
const MAX_CHIP_LEN: usize = 24;

/// Entry point called by the converter before `sanitize`.
pub fn strip_chrome(dom: &mut RcDom) {
    let root = dom.document.clone();
    process_math(&root);
    remove_buttons_and_hidden(&root);
    unwrap_chips(&root);
    process_code_bars(&root);
}

// ---------- tree helpers ----------

fn elements(root: &Handle) -> Vec<Handle> {
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(n) = stack.pop() {
        if matches!(n.data, NodeData::Element { .. }) {
            out.push(n.clone());
        }
        for c in n.children.borrow().iter().rev() {
            stack.push(c.clone());
        }
    }
    out
}

fn parent_of(node: &Handle) -> Option<Handle> {
    let weak = node.parent.take();
    let p = weak.as_ref().and_then(|w| w.upgrade());
    node.parent.set(weak);
    p
}

fn index_in_parent(parent: &Handle, node: &Handle) -> Option<usize> {
    parent.children.borrow().iter().position(|c| Rc::ptr_eq(c, node))
}

fn detach(node: &Handle) {
    if let Some(p) = parent_of(node) {
        p.children.borrow_mut().retain(|c| !Rc::ptr_eq(c, node));
        node.parent.set(None);
    }
}

fn replace_with(node: &Handle, replacement: Vec<Handle>) {
    if let Some(p) = parent_of(node) {
        if let Some(i) = index_in_parent(&p, node) {
            for r in &replacement {
                r.parent.set(Some(Rc::downgrade(&p)));
            }
            p.children.borrow_mut().splice(i..=i, replacement);
            node.parent.set(None);
        }
    }
}

fn unwrap_node(node: &Handle) {
    let kids: Vec<Handle> = node.children.borrow_mut().drain(..).collect();
    replace_with(node, kids);
}

fn is_tag(node: &Handle, tag: &str) -> bool {
    tag_name(node).as_deref() == Some(tag)
}

fn text_content(node: &Handle) -> String {
    let mut out = String::new();
    let mut stack = vec![node.clone()];
    while let Some(n) = stack.pop() {
        if let NodeData::Text { contents } = &n.data {
            out.push_str(&contents.borrow());
        }
        for c in n.children.borrow().iter().rev() {
            stack.push(c.clone());
        }
    }
    out
}

fn contains_tag(node: &Handle, tags: &[&str]) -> bool {
    let mut stack: Vec<Handle> = node.children.borrow().iter().cloned().collect();
    while let Some(n) = stack.pop() {
        if let Some(t) = tag_name(&n) {
            if tags.contains(&t.as_str()) {
                return true;
            }
        }
        stack.extend(n.children.borrow().iter().cloned());
    }
    false
}

fn set_attr(node: &Handle, name: &str, value: &str) {
    if let NodeData::Element { attrs, .. } = &node.data {
        let mut attrs = attrs.borrow_mut();
        for a in attrs.iter_mut() {
            let n: &str = &a.name.local;
            if n.eq_ignore_ascii_case(name) {
                a.value = StrTendril::from(value);
                return;
            }
        }
        attrs.push(Attribute {
            name: QualName::new(None, ns!(), LocalName::from(name)),
            value: StrTendril::from(value),
        });
    }
}

fn normalize_name(s: &str) -> String {
    let lower = s.to_lowercase();
    let joined = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace()).to_string()
}

// ---------- math ----------

fn make_math_node(tex: &str) -> Option<Handle> {
    let dom = parse_html("<rc-math></rc-math>");
    let node = elements(&dom.document).into_iter().find(|n| is_tag(n, "rc-math"))?;
    detach(&node);
    set_attr(&node, "data-tex", tex);
    Some(node)
}

fn format_tex(tex: &str, display: bool) -> Option<String> {
    let one_line = tex.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.is_empty() {
        return None;
    }
    Some(if display { format!("$${one_line}$$") } else { format!("${one_line}$") })
}

fn attr_is_display(node: &Handle) -> bool {
    let truthy = |v: Option<String>| {
        v.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "block" | "true" | "display"))
    };
    truthy(attr(node, "display")) || truthy(attr(node, "data-display")) || truthy(attr(node, "data-display-mode"))
}

fn process_math(root: &Handle) {
    for node in elements(root) {
        if parent_of(&node).is_none() {
            continue;
        }
        let tag = tag_name(&node).unwrap_or_default();
        let (tex, target, display) = if tag == "annotation"
            && attr(&node, "encoding").is_some_and(|e| e.trim().eq_ignore_ascii_case("application/x-tex"))
        {
            // The enclosing <math> element is the container to replace.
            let mut cur = parent_of(&node);
            let mut math = None;
            while let Some(c) = cur {
                if is_tag(&c, "math") {
                    math = Some(c);
                    break;
                }
                cur = parent_of(&c);
            }
            match math {
                Some(m) => {
                    let d = attr_is_display(&m);
                    (text_content(&node), m, d)
                }
                None => continue,
            }
        } else if let Some(t) = attr(&node, "data-latex").or_else(|| attr(&node, "data-tex")) {
            let d = attr_is_display(&node);
            (t, node.clone(), d)
        } else {
            continue;
        };
        if let Some(formatted) = format_tex(&tex, display) {
            if let Some(m) = make_math_node(&formatted) {
                replace_with(&target, vec![m]);
            }
        }
    }
}

// ---------- buttons, hidden text, thinking ----------

fn style_props(node: &Handle) -> Vec<(String, String)> {
    attr(node, "style")
        .map(|s| {
            s.split(';')
                .filter_map(|d| {
                    let (k, v) = d.split_once(':')?;
                    let v: String = v.to_ascii_lowercase().replace("!important", "");
                    Some((k.trim().to_ascii_lowercase(), v.split_whitespace().collect::<Vec<_>>().join("")))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tiny(v: &str) -> bool {
    matches!(v, "0" | "0px" | "1px" | "0.1px" | "0em" | "0rem")
}

fn style_hides(node: &Handle) -> bool {
    let props = style_props(node);
    let get = |k: &str| props.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if get("display") == Some("none") || get("visibility") == Some("hidden") {
        return true;
    }
    false
}

fn style_screen_reader_only(node: &Handle) -> bool {
    let props = style_props(node);
    let get = |k: &str| props.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if let (Some(w), Some(h)) = (get("width"), get("height")) {
        if tiny(w) && tiny(h) {
            return true;
        }
    }
    if get("clip").is_some_and(|c| c.starts_with("rect(0") || c.starts_with("rect(1px,1px,1px,1px")) {
        return true;
    }
    if get("clip-path").is_some_and(|c| c.starts_with("inset(50%") || c.starts_with("inset(100%")) {
        return true;
    }
    if get("font-size") == Some("0") || get("font-size") == Some("0px") {
        return true;
    }
    if get("text-indent").is_some_and(|v| {
        v.trim_end_matches("px").trim_start_matches('-').parse::<f64>().is_ok_and(|n| n >= 999.0) && v.starts_with('-')
    }) {
        return true;
    }
    false
}

fn button_names(node: &Handle) -> Vec<String> {
    let mut names = vec![normalize_name(&text_content(node))];
    for a in ["aria-label", "title"] {
        if let Some(v) = attr(node, a) {
            names.push(normalize_name(&v));
        }
    }
    names
}

fn is_chrome_button(node: &Handle) -> bool {
    let is_button = is_tag(node, "button")
        || attr(node, "role").is_some_and(|r| r.trim().eq_ignore_ascii_case("button"));
    is_button && button_names(node).iter().any(|n| BUTTON_NAMES.contains(&n.as_str()))
}

fn is_thinking_name(name: &str) -> bool {
    let n = normalize_name(name);
    n.len() <= 60 && THINKING_PREFIXES.iter().any(|p| n.starts_with(p))
}

fn is_collapsed_thinking(node: &Handle) -> bool {
    if is_tag(node, "details") {
        if attr(node, "open").is_some() {
            return false;
        }
        let summary = node
            .children
            .borrow()
            .iter()
            .find(|c| is_tag(c, "summary"))
            .map(text_content)
            .unwrap_or_default();
        return is_thinking_name(&summary);
    }
    let collapsed = attr(node, "aria-expanded").is_some_and(|v| v.trim().eq_ignore_ascii_case("false"));
    collapsed && attr(node, "aria-label").is_some_and(|l| is_thinking_name(&l))
}

fn is_hidden(node: &Handle) -> bool {
    if is_tag(node, "html") || is_tag(node, "body") {
        return false;
    }
    if attr(node, "hidden").is_some() {
        return true;
    }
    if attr(node, "aria-hidden").is_some_and(|v| v.trim().eq_ignore_ascii_case("true")) {
        return true;
    }
    if style_hides(node) {
        return true;
    }
    // Screen-reader-only text. A copy that holds math is kept: it may be the only visible text.
    style_screen_reader_only(node) && !contains_tag(node, &["math", "rc-math"]) && !is_tag(node, "math")
}

fn remove_buttons_and_hidden(root: &Handle) {
    for node in elements(root) {
        if parent_of(&node).is_none() {
            continue;
        }
        if is_chrome_button(&node) || is_hidden(&node) || is_collapsed_thinking(&node) {
            detach(&node);
        }
    }
}

// ---------- citation chips ----------

fn unwrap_chips(root: &Handle) {
    for node in elements(root) {
        let tag = tag_name(&node).unwrap_or_default();
        if !matches!(tag.as_str(), "span" | "sup") || parent_of(&node).is_none() {
            continue;
        }
        let kids = node.children.borrow();
        let mut links = 0;
        let mut other = false;
        for c in kids.iter() {
            match &c.data {
                NodeData::Element { .. } if is_tag(c, "a") => links += 1,
                NodeData::Text { contents } if contents.borrow().trim().is_empty() => {}
                _ => other = true,
            }
        }
        drop(kids);
        if links == 1 && !other && text_content(&node).trim().chars().count() <= MAX_CHIP_LEN {
            unwrap_node(&node);
        }
    }
}

// ---------- code header bars ----------

fn label_language(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase();
    if t.split_whitespace().count() == 1 && LANGUAGES.contains(&t.as_str()) {
        Some(t)
    } else {
        None
    }
}

fn is_short_bar(node: &Handle) -> bool {
    !contains_tag(node, &["pre", "code", "table"])
        && !is_tag(node, "code")
        && text_content(node).trim().chars().count() <= MAX_BAR_LEN
}

fn element_siblings_before(node: &Handle) -> Vec<Handle> {
    let Some(p) = parent_of(node) else { return Vec::new() };
    let kids = p.children.borrow();
    let idx = kids.iter().position(|c| Rc::ptr_eq(c, node)).unwrap_or(0);
    kids[..idx].iter().filter(|c| matches!(c.data, NodeData::Element { .. })).cloned().collect()
}

fn first_descendant_code(pre: &Handle) -> Option<Handle> {
    elements(pre).into_iter().skip(1).find(|n| is_tag(n, "code"))
}

fn apply_language(pre: &Handle, lang: &str) {
    let direct_code = pre.children.borrow().iter().find(|c| is_tag(c, "code")).cloned();
    let target = direct_code.unwrap_or_else(|| pre.clone());
    let existing = attr(&target, "class").unwrap_or_default();
    set_attr(&target, "class", &format!("language-{lang} {existing}").trim().to_string());
}

fn process_code_bars(root: &Handle) {
    for pre in elements(root).into_iter().filter(|n| is_tag(n, "pre")) {
        if parent_of(&pre).is_none() {
            continue;
        }
        let mut label: Option<String> = None;
        let mut bars: Vec<Handle> = Vec::new();

        // Bars inside the pre: earlier siblings of the branch that holds the code.
        if let Some(code) = first_descendant_code(&pre) {
            let mut cur = code;
            while let Some(p) = parent_of(&cur) {
                if Rc::ptr_eq(&cur, &pre) {
                    break;
                }
                for sib in element_siblings_before(&cur) {
                    if !is_tag(&sib, "code") && is_short_bar(&sib) {
                        if label.is_none() {
                            label = label_language(&text_content(&sib));
                        }
                        bars.push(sib);
                    }
                }
                if Rc::ptr_eq(&p, &pre) {
                    break;
                }
                cur = p;
            }
        }

        // Bar just before the pre: dropped only when its label is a known language.
        if let Some(prev) = element_siblings_before(&pre).pop() {
            let tag = tag_name(&prev).unwrap_or_default();
            if matches!(tag.as_str(), "div" | "span") && is_short_bar(&prev) {
                if let Some(l) = label_language(&text_content(&prev)) {
                    label = Some(l);
                    bars.push(prev);
                }
            }
        }

        for b in bars {
            detach(&b);
        }
        // The converter only sees a `code` that is a direct child of `pre`; lift the class
        // of a nested one.
        if label.is_none() {
            let nested = first_descendant_code(&pre)
                .filter(|c| parent_of(c).is_some_and(|p| !Rc::ptr_eq(&p, &pre)));
            if let Some(code) = nested {
                label = attr(&code, "class").and_then(|cl| {
                    cl.split_whitespace().find_map(|t| {
                        let l = t.to_ascii_lowercase();
                        l.strip_prefix("language-").or_else(|| l.strip_prefix("lang-")).map(str::to_string)
                    })
                });
            }
        }
        if let Some(l) = label {
            apply_language(&pre, &l);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::convert::html_to_markdown as md;

    #[test]
    fn copy_and_feedback_buttons_removed_text_kept() {
        let out = md("<p>Answer</p><button>Copy</button><button aria-label=\"Good response\">x</button><div role=button title=\"Read aloud\">y</div><button>Submit order</button>");
        assert_eq!(out, "Answer\n\nSubmit order");
    }

    #[test]
    fn hidden_text_removed() {
        let out = md("<p>Shown</p><span hidden>a</span><span aria-hidden=\"true\">b</span><span style=\"display:none\">c</span><span style=\"position:absolute;width:1px;height:1px;overflow:hidden\">d</span>");
        assert_eq!(out, "Shown");
    }

    #[test]
    fn collapsed_thinking_removed() {
        let out = md("<details><summary>Thinking</summary><p>secret</p></details><p>Real</p>");
        assert_eq!(out, "Real");
    }

    #[test]
    fn citation_chip_keeps_link() {
        let out = md("<p>Fact<span><a href=\"https://e.com\">1</a></span>.</p>");
        assert_eq!(out, "Fact[1](https://e.com).");
    }

    #[test]
    fn header_bar_label_becomes_info_string() {
        let out = md("<div><div>python<button>Copy code</button></div><pre><code>print(1)</code></pre></div>");
        assert_eq!(out, "```python\nprint(1)\n```");
    }

    #[test]
    fn language_class_used_without_bar_label() {
        let out = md("<pre><div>Copy code</div><div><code class=\"language-rust\">fn x(){}</code></div></pre>");
        assert_eq!(out, "```rust\nfn x(){}\n```");
        assert_eq!(md("<pre><code>x</code></pre>"), "```\nx\n```");
    }

    #[test]
    fn math_with_annotation_emitted_once() {
        let out = md("<p>See <span><span><math><semantics><mrow><mi>x</mi></mrow><annotation encoding=\"application/x-tex\">x_1^2</annotation></semantics></math></span><span aria-hidden=\"true\">x12</span></span> ok</p>");
        assert_eq!(out, "See $x_1^2$ ok");
        let block = md("<p><math display=\"block\"><annotation encoding=\"application/x-tex\">\\frac{a}{b}</annotation></math></p>");
        assert_eq!(block, "$$\\frac{a}{b}$$");
    }

    #[test]
    fn math_without_annotation_emits_visible_text_once() {
        let out = md("<p><span><svg><text>E</text></svg><span aria-hidden=\"true\">E=mc2</span><span style=\"clip:rect(0,0,0,0);width:1px;height:1px\"><math><mi>E=mc2</mi></math></span></span></p>");
        assert_eq!(out, "E=mc2");
    }
}
