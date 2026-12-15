//! Unit tests for the AI-tool chrome pre-pass (task 8.2). Every snippet is synthetic and uses
//! only semantic HTML, ARIA and inline style, never a tool's class names.

use super::convert::html_to_markdown as md;

#[test]
fn copy_button_removed() {
    assert_eq!(md("<p>Answer</p><button>Copy</button>"), "Answer");
    assert_eq!(md("<p>Answer</p><button aria-label=\"Copy to clipboard\"><svg></svg></button>"), "Answer");
}

#[test]
fn regenerate_button_removed() {
    assert_eq!(md("<p>Answer</p><button title=\"Regenerate response\">↻</button>"), "Answer");
    assert_eq!(md("<p>Answer</p><div role=\"button\">Regenerate</div>"), "Answer");
}

#[test]
fn feedback_buttons_removed() {
    let out = md("<p>Answer</p><div><button aria-label=\"Good response\">👍</button><button aria-label=\"Bad response\">👎</button></div>");
    assert_eq!(out, "Answer");
}

#[test]
fn share_and_read_aloud_buttons_removed() {
    let out = md("<p>Answer</p><span role=\"button\" aria-label=\"Share\">s</span><button>Read aloud</button>");
    assert_eq!(out, "Answer");
}

#[test]
fn button_names_match_case_insensitively_but_other_buttons_stay() {
    assert_eq!(md("<p>A</p><button>COPY CODE</button>"), "A");
    assert_eq!(md("<p>A</p><button>Copy this recipe</button>"), "A\n\nCopy this recipe");
}

#[test]
fn citation_chip_keeps_cited_text_and_link() {
    let out = md("<p>Rust is memory safe<sup><a href=\"https://example.com/rust\">2</a></sup>.</p>");
    assert_eq!(out, "Rust is memory safe[2](https://example.com/rust).");
}

#[test]
fn hidden_and_aria_hidden_text_removed() {
    let out = md("<p>Seen<span hidden>one</span><span aria-hidden=\"true\">two</span><span style=\"visibility: hidden\">three</span><span style=\"display:none !important\">four</span></p>");
    assert_eq!(out, "Seen");
}

#[test]
fn screen_reader_only_text_removed() {
    let out = md("<p>Seen<span style=\"position:absolute;clip:rect(0 0 0 0);width:1px;height:1px\">sr</span></p>");
    assert_eq!(out, "Seen");
}

#[test]
fn collapsed_thinking_block_removed_but_open_one_kept() {
    assert_eq!(md("<details><summary>Thought for 8 seconds</summary><p>hidden plan</p></details><p>Final</p>"), "Final");
    assert_eq!(
        md("<div aria-expanded=\"false\" aria-label=\"Show thinking\"><p>plan</p></div><p>Final</p>"),
        "Final"
    );
    let open = md("<details open><summary>Thinking</summary><p>visible plan</p></details>");
    assert!(open.contains("visible plan"), "{open}");
}

#[test]
fn code_header_bar_dropped_and_language_kept() {
    let out = md("<div><div><span>python</span><button>Copy code</button></div><pre><code>print(1)</code></pre></div>");
    assert_eq!(out, "```python\nprint(1)\n```");
}

#[test]
fn unknown_bar_label_gives_no_info_string() {
    let out = md("<pre><div>My snippet</div><code>x = 1</code></pre>");
    assert_eq!(out, "```\nx = 1\n```");
}

#[test]
fn language_class_on_code_is_used() {
    assert_eq!(md("<pre><code class=\"language-python\">x = 1</code></pre>"), "```python\nx = 1\n```");
}

#[test]
fn katex_style_math_uses_tex_once() {
    let html = "<p>Area <span><span><math><semantics><mrow><mi>π</mi><msup><mi>r</mi><mn>2</mn></msup></mrow>\
                <annotation encoding=\"application/x-tex\">\\pi r^2</annotation></semantics></math></span>\
                <span aria-hidden=\"true\"><span>πr2</span></span></span> here</p>";
    assert_eq!(md(html), "Area $\\pi r^2$ here");
}

#[test]
fn data_latex_display_math_uses_double_dollars() {
    assert_eq!(md("<div data-latex=\"E = mc^2\" data-display=\"block\">E=mc²</div>"), "$$E = mc^2$$");
}

#[test]
fn mathjax_style_math_without_tex_emits_visible_text_once() {
    let html = "<p><span><svg><text>x</text></svg><span style=\"position:absolute;width:1px;height:1px;overflow:hidden\"><math><mi>x</mi><mo>+</mo><mn>1</mn></math></span></span></p>";
    assert_eq!(md(html), "x+1");
}

#[test]
fn conversion_takes_no_source_name() {
    // `html_to_markdown` has no source parameter, so identical HTML converts identically
    // whatever tool the caller believes it came from (Req 14.4, 14.5). Spot-check that the
    // same snippet gives the same output when converted repeatedly with chrome present.
    let html = "<p>Hi</p><button>Copy</button><pre><code class=\"language-js\">a()</code></pre>";
    let first = md(html);
    for _ in 0..5 {
        assert_eq!(md(html), first);
    }
    let _: fn(&str) -> String = md; // signature check: input HTML only
}
