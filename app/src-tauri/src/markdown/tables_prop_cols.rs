//! Property 2: every produced table row has the delimiter row's cell count.

use super::convert::html_to_markdown;
use proptest::prelude::*;

/// Number of `|` not preceded by an odd run of backslashes.
fn unescaped_pipes(line: &str) -> usize {
    let mut n = 0;
    let mut backslashes = 0;
    for c in line.chars() {
        match c {
            '\\' => backslashes += 1,
            '|' => {
                if backslashes % 2 == 0 {
                    n += 1;
                }
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
    }
    n
}

#[derive(Debug, Clone)]
struct Cell {
    text: String,
    colspan: u8,
    rowspan: u8,
}

fn cell_text() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("   ".to_string()),
        "[a-z0-9 |\\\\\n]{0,12}",
        "[a-z]{1,4}(\\||<br>|\n|<br/>)[a-z]{1,4}",
        "[a-z]{1,3}\\\\\\|[a-z]{0,3}",
    ]
}

fn cell() -> impl Strategy<Value = Cell> {
    (cell_text(), prop_oneof![3 => Just(1u8), 1 => 0u8..6], prop_oneof![3 => Just(1u8), 1 => 0u8..6])
        .prop_map(|(text, colspan, rowspan)| Cell { text, colspan, rowspan })
}

fn rows(min_first: usize) -> impl Strategy<Value = Vec<Vec<Cell>>> {
    (
        proptest::collection::vec(cell(), min_first..6),
        proptest::collection::vec(proptest::collection::vec(cell(), 1..7), 0..6),
    )
        .prop_map(|(mut first, rest)| {
            first[0].text = "h0".into();
            first[1].text = "h1".into();
            let mut all = vec![first];
            all.extend(rest);
            all
        })
}

fn span_attrs(c: &Cell) -> String {
    let mut s = String::new();
    if c.colspan != 1 {
        s.push_str(&format!(" colspan=\"{}\"", c.colspan));
    }
    if c.rowspan != 1 {
        s.push_str(&format!(" rowspan=\"{}\"", c.rowspan));
    }
    s
}

fn real_table(rows: &[Vec<Cell>], header: bool) -> String {
    let mut s = String::from("<table>");
    for (i, r) in rows.iter().enumerate() {
        s.push_str("<tr>");
        for c in r {
            let tag = if header && i == 0 { "th" } else { "td" };
            s.push_str(&format!("<{tag}{}>{}</{tag}>", span_attrs(c), c.text));
        }
        s.push_str("</tr>");
    }
    s + "</table>"
}

fn aria_table(rows: &[Vec<Cell>]) -> String {
    let mut s = String::from("<div role=\"table\">");
    for r in rows {
        s.push_str("<div role=\"row\">");
        for c in r {
            s.push_str(&format!("<div role=\"cell\"{}>{}</div>", span_attrs(c), c.text));
        }
        s.push_str("</div>");
    }
    s + "</div>"
}

fn div_grid(rows: &[Vec<Cell>]) -> String {
    let width = rows[0].len();
    // A div grid needs at least two rows; add an empty one when the strategy made one.
    let mut rows = rows.to_vec();
    if rows.len() < 2 {
        rows.push(Vec::new());
    }
    let mut s = String::from("<div>");
    for r in &rows {
        s.push_str("<div>");
        for i in 0..width {
            let t = r.get(i).map(|c| c.text.as_str()).unwrap_or("");
            s.push_str(&format!("<div>{t}</div>"));
        }
        s.push_str("</div>");
    }
    s + "</div>"
}

fn check(html: &str) -> Result<(), TestCaseError> {
    let out = html_to_markdown(html);
    let lines: Vec<&str> = out.lines().collect();
    prop_assert!(lines.len() >= 2, "no table produced: {out:?}");
    let delimiter = lines[1];
    prop_assert!(delimiter.contains("---"), "line 2 is not a delimiter: {out:?}");
    let expected = unescaped_pipes(delimiter);
    prop_assert!(expected >= 3, "delimiter has fewer than two cells: {out:?}");
    for line in &lines {
        prop_assert_eq!(unescaped_pipes(line), expected, "row differs from delimiter in {:?}", out);
    }
    Ok(())
}

// Feature: rich-markdown-capture, Property 2: Every produced table row matches the delimiter row's cell count
// **Validates: Requirements 3.1, 3.5, 3.13**
proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn real_table_rows_match_delimiter(r in rows(2), header in any::<bool>()) {
        check(&real_table(&r, header))?;
    }

    #[test]
    fn aria_table_rows_match_delimiter(r in rows(2)) {
        check(&aria_table(&r))?;
    }

    #[test]
    fn div_grid_rows_match_delimiter(r in rows(2)) {
        check(&div_grid(&r))?;
    }
}
