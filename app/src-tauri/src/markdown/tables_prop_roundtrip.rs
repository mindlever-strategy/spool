//! Property 3: a rendered pipe table parses back to the same cells, and rendering the parsed
//! grid again gives the same text.

use super::tables::{render_grid, TableGrid};
use proptest::prelude::*;

/// Splits one table line into cells. `\|` is a literal pipe and `<br>` is a line break.
fn parse_line(line: &str) -> Vec<String> {
    let inner = line.trim();
    let inner = inner.strip_prefix('|').unwrap_or(inner);
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                cur.push('|');
            }
            '|' => cells.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    // Text after the last unescaped pipe is not a cell (the closing pipe ends the row).
    if !cur.trim().is_empty() {
        cells.push(cur);
    }
    cells.into_iter().map(|c| c.trim().replace("<br>", "\n")).collect()
}

/// Parses a rendered table: header row, delimiter row, body rows. Cell text is logical
/// (real pipes and `\n` line breaks).
fn parse_table(md: &str) -> Vec<Vec<String>> {
    let lines: Vec<&str> = md.lines().collect();
    assert!(lines.len() >= 2, "table needs header and delimiter: {md:?}");
    let delimiter = parse_line(lines[1]);
    assert!(delimiter.iter().all(|c| c == "---"), "bad delimiter row: {md:?}");
    let mut rows = vec![parse_line(lines[0])];
    rows.extend(lines[2..].iter().map(|l| parse_line(l)));
    for r in &rows {
        assert_eq!(r.len(), delimiter.len(), "row width differs in {md:?}");
    }
    rows
}

/// Logical cell: lines of trimmed, non-empty text that may contain pipes.
fn logical_cell() -> impl Strategy<Value = Vec<String>> {
    proptest::collection::vec("[a-z0-9]([a-z0-9 |]{0,6}[a-z0-9|])?", 0..3)
}

fn encode(lines: &[String]) -> String {
    lines.join("<br>").replace('|', "\\|")
}

fn logical_grid() -> impl Strategy<Value = Vec<Vec<Vec<String>>>> {
    (1usize..6, 1usize..6).prop_flat_map(|(w, h)| {
        proptest::collection::vec(proptest::collection::vec(logical_cell(), w), h)
    })
}

// Feature: rich-markdown-capture, Property 3: Table round-trip through parse/serialize is stable
// **Validates: Requirements 3.12**
proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn render_parse_render_is_stable(logical in logical_grid()) {
        let rows: Vec<Vec<String>> =
            logical.iter().map(|r| r.iter().map(|c| encode(c)).collect()).collect();
        let grid = TableGrid { rows, has_header: false };
        let first = render_grid(&grid);

        let parsed = parse_table(&first);
        prop_assert_eq!(parsed.len(), logical.len());
        for (r, row) in parsed.iter().enumerate() {
            prop_assert_eq!(row.len(), logical[r].len());
            for (c, text) in row.iter().enumerate() {
                prop_assert_eq!(text, &logical[r][c].join("\n"), "cell ({}, {})", r, c);
            }
        }

        // Serialize the parsed cells again.
        let regrid = TableGrid {
            rows: parsed
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|t| {
                            let lines: Vec<String> = t
                                .split('\n')
                                .filter(|l| !l.is_empty())
                                .map(str::to_string)
                                .collect();
                            encode(&lines)
                        })
                        .collect()
                })
                .collect(),
            has_header: true,
        };
        prop_assert_eq!(render_grid(&regrid), first);
    }
}
