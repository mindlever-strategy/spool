//! Removes Markdown image references (`![alt](target)`) from text so that
//! file names and alt text never reach the search index or the AI tagger.
//! Pure and dependency-free.

/// Returns the index just past the closing delimiter that matches the opener
/// at `start - 1`, honoring nesting and backslash escapes. `start` is the
/// index right after the opening byte.
fn find_close(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1, // skip the escaped byte
            b if b == open => depth += 1,
            b if b == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Replaces every complete `![alt](target)` with one space, then collapses
/// whitespace runs to a single space. Unterminated syntax stays as written.
pub fn strip_image_refs(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut last = 0; // start of the pending literal run
    while i < bytes.len() {
        if bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[') {
            if let Some(alt_end) = find_close(bytes, i + 2, b'[', b']') {
                if bytes.get(alt_end) == Some(&b'(') {
                    if let Some(end) = find_close(bytes, alt_end + 1, b'(', b')') {
                        out.push_str(&s[last..i]);
                        out.push(' ');
                        i = end;
                        last = end;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);

    let mut collapsed = String::with_capacity(out.len());
    let mut in_ws = false;
    for c in out.chars() {
        if c.is_whitespace() {
            if !in_ws {
                collapsed.push(' ');
            }
            in_ws = true;
        } else {
            collapsed.push(c);
            in_ws = false;
        }
    }
    collapsed
}

/// Replaces each complete `![alt](target)` for which `f(alt, target)` returns `Some`, keeping
/// every other character exactly as written (no whitespace collapsing). Uses the same
/// bracket matching as `strip_image_refs`.
pub fn map_image_refs(s: &str, mut f: impl FnMut(&str, &str) -> Option<String>) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut last = 0;
    while i < bytes.len() {
        if bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[') {
            if let Some(alt_end) = find_close(bytes, i + 2, b'[', b']') {
                if bytes.get(alt_end) == Some(&b'(') {
                    if let Some(end) = find_close(bytes, alt_end + 1, b'(', b')') {
                        let alt = &s[i + 2..alt_end - 1];
                        let target = &s[alt_end + 1..end - 1];
                        if let Some(rep) = f(alt, target) {
                            out.push_str(&s[last..i]);
                            out.push_str(&rep);
                            last = end;
                        }
                        i = end;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::{map_image_refs, strip_image_refs};

    #[test]
    fn map_replaces_only_chosen_refs_and_keeps_layout() {
        let s = "a\n\n![Image](recall-image:x.png)  ![web](https://e.com/(1).png)\nz";
        let out = map_image_refs(s, |alt, t| t.strip_prefix("recall-image:").map(|n| format!("[{alt}:{n}]")));
        assert_eq!(out, "a\n\n[Image:x.png]  ![web](https://e.com/(1).png)\nz");
        assert_eq!(map_image_refs("![a](b", |_, _| Some("X".into())), "![a](b");
        assert_eq!(map_image_refs("日本 ![é](t) ü", |_, _| Some("·".into())), "日本 · ü");
    }

    #[test]
    fn removes_simple_reference() {
        assert_eq!(
            strip_image_refs("a ![cat](recall-image:abc.png) b"),
            "a b"
        );
    }

    #[test]
    fn handles_nested_brackets_in_alt() {
        assert_eq!(strip_image_refs("x![a [b] c](p.png)y"), "x y");
    }

    #[test]
    fn handles_parentheses_in_target() {
        assert_eq!(
            strip_image_refs("![a](https://e.com/x_(1).png) tail"),
            " tail"
        );
    }

    #[test]
    fn unterminated_syntax_unchanged() {
        assert_eq!(strip_image_refs("![alt](no close"), "![alt](no close");
        assert_eq!(strip_image_refs("![alt] (x)"), "![alt] (x)");
        assert_eq!(strip_image_refs("![alt"), "![alt");
    }

    #[test]
    fn plain_links_and_multibyte_text_kept() {
        assert_eq!(strip_image_refs("[l](u) 日本語 ![i](p) é"), "[l](u) 日本語 é");
    }
}
