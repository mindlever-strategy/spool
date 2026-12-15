//! Markdown escaping and code fence helpers.

/// Backslash-escapes Markdown-significant characters in text that sits outside code.
///
/// Always escaped: `\`, `` ` ``, `*`, `_`, `#`, `[`, `]`, `>`.
/// At the start of a line (after optional spaces or tabs) also escaped: a `-` or `+`,
/// and the `.` of a number followed by `.` (so `1.` becomes `1\.`).
pub fn escape_markdown_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut line_start = true;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' | '\r' => {
                out.push(c);
                line_start = true;
                continue;
            }
            ' ' | '\t' if line_start => {
                out.push(c);
                continue;
            }
            '\\' | '`' | '*' | '_' | '#' | '[' | ']' | '>' => {
                out.push('\\');
                out.push(c);
            }
            '-' | '+' if line_start => {
                out.push('\\');
                out.push(c);
            }
            '0'..='9' if line_start => {
                // Collect the whole digit run, then escape a following dot.
                out.push(c);
                while let Some(&d) = chars.peek() {
                    if d.is_ascii_digit() {
                        out.push(d);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if chars.peek() == Some(&'.') {
                    chars.next();
                    out.push_str("\\.");
                }
            }
            _ => out.push(c),
        }
        line_start = false;
    }
    out
}

/// Returns a backtick run strictly longer than the longest backtick run in `code`.
/// The minimum length is 3 for blocks and 1 for inline code.
pub fn fence_for(code: &str, inline: bool) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for c in code.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let min = if inline { 1 } else { 3 };
    "`".repeat((longest + 1).max(min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_is_longer_than_longest_run() {
        assert_eq!(fence_for("a ``` b `` c", false), "````");
        assert_eq!(fence_for("a `` b", true), "```");
        assert_eq!(fence_for("a ` b", true), "``");
    }

    #[test]
    fn fence_minimums() {
        assert_eq!(fence_for("plain", false), "```");
        assert_eq!(fence_for("plain", true), "`");
        assert_eq!(fence_for("", false), "```");
    }

    #[test]
    fn escapes_inline_specials() {
        assert_eq!(escape_markdown_text(r"a\b`c*d_e#f[g]h>i"), r"a\\b\`c\*d\_e\#f\[g\]h\>i");
    }

    #[test]
    fn escapes_line_leading_markers() {
        assert_eq!(escape_markdown_text("1. a"), "1\\. a");
        assert_eq!(escape_markdown_text("- a"), "\\- a");
        assert_eq!(escape_markdown_text("+ a"), "\\+ a");
        assert_eq!(escape_markdown_text("x\n12. b\n# c\n> d"), "x\n12\\. b\n\\# c\n\\> d");
    }

    #[test]
    fn mid_line_markers_untouched() {
        assert_eq!(escape_markdown_text("a - b + c 1. d"), "a - b + c 1. d");
    }
}
