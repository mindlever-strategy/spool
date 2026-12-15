//! Table conversion (Requirement 3). Real `table` elements, ARIA tables and `div` grids all
//! feed one `TableGrid`, which `render_grid` writes as a GFM pipe table.

use super::convert::{attr, inline_children, role_is, tag_name};
use markup5ever_rcdom::{Handle, NodeData};

/// Widest table kept. Wider spans are clipped.
const MAX_COLS: usize = 512;
/// Upper bound of grid positions filled by span expansion.
const MAX_PLACED: usize = 200_000;
/// Largest `rowspan` or `colspan` honored.
const MAX_SPAN: usize = 256;

/// Selected cells before rendering: row-major, spans expanded, rows padded to equal length.
/// Cell text already has `|` escaped and line breaks turned into `<br>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableGrid {
    pub rows: Vec<Vec<String>>,
    /// True if row 0 came from a real header (`thead`, all `th`, all `columnheader`).
    pub has_header: bool,
}

struct RawCell {
    /// Inline Markdown of the cell, trimmed. May contain hard breaks as `  \n`.
    text: String,
    colspan: usize,
    rowspan: usize,
    header: bool,
}

struct RawRow {
    cells: Vec<RawCell>,
    header: bool,
}

// ---------- detection ----------

fn element_children(node: &Handle) -> Vec<Handle> {
    node.children
        .borrow()
        .iter()
        .filter(|c| matches!(c.data, NodeData::Element { .. }))
        .cloned()
        .collect()
}

fn is_real_table(node: &Handle) -> bool {
    tag_name(node).as_deref() == Some("table") || role_is(node, "table") || role_is(node, "grid")
}

const CELL_FORBIDDEN: &[&str] = &[
    "div", "p", "table", "ul", "ol", "li", "pre", "blockquote", "h1", "h2", "h3", "h4", "h5",
    "h6", "hr", "section", "article", "img", "form",
];

/// True when `node` or a descendant (excluding `node` itself if `skip_self`) matches.
fn any_descendant(node: &Handle, test: &dyn Fn(&Handle) -> bool) -> bool {
    let mut stack: Vec<Handle> = element_children(node);
    while let Some(n) = stack.pop() {
        if test(&n) {
            return true;
        }
        stack.extend(element_children(&n));
    }
    false
}

/// Heuristic CSS-grid table: a `div` whose children are all `div` rows with the same number
/// (at least two) of cells, no cell holds block content, and no real table is inside.
fn is_div_grid(node: &Handle) -> bool {
    if tag_name(node).as_deref() != Some("div") {
        return false;
    }
    let rows = element_children(node);
    if rows.len() < 2 || rows.iter().any(|r| tag_name(r).as_deref() != Some("div")) {
        return false;
    }
    let mut width = None;
    let mut all_cells = Vec::new();
    for r in &rows {
        let cells = element_children(r);
        if cells.len() < 2 || *width.get_or_insert(cells.len()) != cells.len() {
            return false;
        }
        all_cells.extend(cells);
    }
    let forbidden = |n: &Handle| tag_name(n).is_some_and(|t| CELL_FORBIDDEN.contains(&t.as_str()));
    if all_cells.iter().any(|c| forbidden(c) && tag_name(c).as_deref() != Some("div")) {
        return false;
    }
    if all_cells.iter().any(|c| any_descendant(c, &forbidden)) {
        return false;
    }
    !any_descendant(node, &is_real_table)
}

/// True for elements the block walker must hand to `convert_table`.
pub fn is_table_like(node: &Handle) -> bool {
    is_real_table(node) || is_div_grid(node)
}

// ---------- parsing ----------

fn is_cell(node: &Handle) -> bool {
    matches!(tag_name(node).as_deref(), Some("td") | Some("th"))
        || ["cell", "gridcell", "columnheader", "rowheader"].iter().any(|r| role_is(node, r))
}

fn is_header_cell(node: &Handle) -> bool {
    tag_name(node).as_deref() == Some("th") || role_is(node, "columnheader")
}

fn is_row(node: &Handle) -> bool {
    tag_name(node).as_deref() == Some("tr") || role_is(node, "row")
}

fn span(node: &Handle, name: &str) -> usize {
    attr(node, name)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, MAX_SPAN))
        .unwrap_or(1)
}

fn raw_cell(node: &Handle) -> RawCell {
    RawCell {
        text: inline_children(node, 0).trim().to_string(),
        colspan: span(node, "colspan"),
        rowspan: span(node, "rowspan"),
        header: is_header_cell(node),
    }
}

fn parse_row(row: &Handle, in_thead: bool) -> RawRow {
    let mut cells: Vec<RawCell> = Vec::new();
    let mut stack: Vec<Handle> = element_children(row);
    stack.reverse();
    while let Some(n) = stack.pop() {
        if is_cell(&n) {
            cells.push(raw_cell(&n));
        } else {
            let mut kids = element_children(&n);
            kids.reverse();
            stack.extend(kids);
        }
    }
    if cells.is_empty() && tag_name(row).as_deref() != Some("tr") {
        // Rows built from plain divs: every child element is a cell.
        cells = element_children(row)
            .iter()
            .map(|c| RawCell {
                text: inline_children(c, 0).trim().to_string(),
                colspan: 1,
                rowspan: 1,
                header: false,
            })
            .collect();
    }
    let header = in_thead || (!cells.is_empty() && cells.iter().all(|c| c.header));
    RawRow { cells, header }
}

fn parse_rows(root: &Handle) -> Vec<RawRow> {
    let mut rows = Vec::new();
    let mut stack: Vec<(Handle, bool)> =
        element_children(root).into_iter().rev().map(|c| (c, false)).collect();
    while let Some((n, in_thead)) = stack.pop() {
        if is_row(&n) {
            let row = parse_row(&n, in_thead);
            if !row.cells.is_empty() {
                rows.push(row);
            }
        } else {
            let head = in_thead || tag_name(&n).as_deref() == Some("thead");
            for c in element_children(&n).into_iter().rev() {
                stack.push((c, head));
            }
        }
    }
    if rows.is_empty() && is_div_grid(root) {
        for r in element_children(root) {
            let row = parse_row(&r, false);
            if !row.cells.is_empty() {
                rows.push(row);
            }
        }
    }
    rows
}

// ---------- grid ----------

/// Escapes `|` that is not already escaped.
fn escape_pipes(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut backslashes = 0usize;
    for c in s.chars() {
        match c {
            '\\' => {
                backslashes += 1;
                out.push(c);
            }
            '|' => {
                if backslashes % 2 == 0 {
                    out.push('\\');
                }
                out.push('|');
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                out.push(c);
            }
        }
    }
    out
}

/// Cell text for a table row: line breaks become `<br>`, pipes are escaped.
fn cell_text(raw: &str) -> String {
    let lines: Vec<&str> = raw
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    escape_pipes(&lines.join("<br>"))
}

fn build_from_rows(rows: &[RawRow]) -> Option<TableGrid> {
    let n = rows.len();
    let mut placed: Vec<Vec<Option<String>>> = vec![Vec::new(); n];
    let mut budget = MAX_PLACED;
    for (r, row) in rows.iter().enumerate() {
        let mut c = 0usize;
        for cell in &row.cells {
            while placed[r].get(c).is_some_and(|x| x.is_some()) {
                c += 1;
            }
            if c >= MAX_COLS {
                break;
            }
            let text = cell_text(&cell.text);
            for dr in 0..cell.rowspan {
                let rr = r + dr;
                if rr >= n {
                    break;
                }
                for dc in 0..cell.colspan {
                    let cc = c + dc;
                    if cc >= MAX_COLS || budget == 0 {
                        break;
                    }
                    if placed[rr].len() <= cc {
                        placed[rr].resize(cc + 1, None);
                    }
                    if placed[rr][cc].is_none() {
                        placed[rr][cc] = Some(text.clone());
                        budget -= 1;
                    }
                }
            }
            c += cell.colspan;
        }
    }
    let width = placed.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return None;
    }
    let grid_rows = placed
        .into_iter()
        .map(|mut r| {
            r.resize(width, None);
            r.into_iter().map(Option::unwrap_or_default).collect()
        })
        .collect();
    Some(TableGrid { rows: grid_rows, has_header: rows[0].header })
}

fn non_empty_cells(rows: &[RawRow]) -> usize {
    rows.iter().flat_map(|r| &r.cells).filter(|c| !c.text.is_empty()).count()
}

/// Builds the grid of a table-like node. `None` when fewer than two cells have text.
#[allow(dead_code)] // public grid builder kept for callers that need the raw grid
pub fn build_grid(table_like: &Handle) -> Option<TableGrid> {
    let rows = parse_rows(table_like);
    if non_empty_cells(&rows) < 2 {
        return None;
    }
    build_from_rows(&rows)
}

/// Writes a pipe table: header row (row 0), delimiter row, one line per body row.
pub fn render_grid(grid: &TableGrid) -> String {
    let width = grid.rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let line = |row: &Vec<String>| {
        let mut cells: Vec<&str> = row.iter().map(String::as_str).collect();
        cells.resize(width, "");
        format!("| {} |", cells.join(" | "))
    };
    let mut lines: Vec<String> = Vec::with_capacity(grid.rows.len() + 1);
    for (i, row) in grid.rows.iter().enumerate() {
        lines.push(line(row));
        if i == 0 {
            lines.push(format!("| {} |", vec!["---"; width].join(" | ")));
        }
    }
    lines.join("\n")
}

/// Entry point for the converter. Returns a pipe table, the plain text of a lone cell, or
/// `None` when there is no text (the converter then walks the children as a container).
pub fn convert_table(node: &Handle) -> Option<String> {
    let rows = parse_rows(node);
    let body = match non_empty_cells(&rows) {
        0 => return None,
        1 => rows
            .iter()
            .flat_map(|r| &r.cells)
            .find(|c| !c.text.is_empty())
            .map(|c| c.text.clone())?,
        _ => render_grid(&build_from_rows(&rows)?),
    };
    // A real table's caption is text the grid does not carry.
    let caption = element_children(node)
        .iter()
        .find(|c| tag_name(c).as_deref() == Some("caption"))
        .map(|c| inline_children(c, 0).trim().to_string())
        .filter(|t| !t.is_empty());
    Some(match caption {
        Some(c) => format!("{c}\n\n{body}"),
        None => body,
    })
}

#[cfg(test)]
mod tests {
    use super::super::convert::html_to_markdown as md;
    use super::*;

    #[test]
    fn complete_table() {
        let out = md("<table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>");
        assert_eq!(out, "| A | B |\n| --- | --- |\n| 1 | 2 |");
    }

    #[test]
    fn no_header_first_row_becomes_header_once() {
        let out = md("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>");
        assert_eq!(out, "| a | b |\n| --- | --- |\n| c | d |");
    }

    #[test]
    fn ragged_rows_are_padded() {
        let out = md("<table><tr><td>a</td><td>b</td><td>c</td></tr><tr><td>d</td></tr></table>");
        assert_eq!(out, "| a | b | c |\n| --- | --- | --- |\n| d |  |  |");
    }

    #[test]
    fn pipes_and_line_breaks() {
        let out = md("<table><tr><td>a|b</td><td>x<br>y</td></tr></table>");
        assert_eq!(out, "| a\\|b | x<br>y |\n| --- | --- |");
    }

    #[test]
    fn spans_repeat_text() {
        let out = md("<table><tr><td colspan=2>wide</td><td>c</td></tr><tr><td rowspan=2>t</td><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>");
        assert_eq!(
            out,
            "| wide | wide | c |\n| --- | --- | --- |\n| t | 1 | 2 |\n| t | 3 | 4 |"
        );
    }

    #[test]
    fn single_cell_is_plain_text() {
        assert_eq!(md("<table><tr><td>only</td></tr></table>"), "only");
    }

    #[test]
    fn empty_cells_make_no_table_and_keep_surrounding_text() {
        let out = md("<p>before</p><table><tr><td></td><td> </td></tr></table><p>after</p>");
        assert_eq!(out, "before\n\nafter");
    }

    #[test]
    fn surrounding_text_has_one_blank_line() {
        let out = md("<p>before</p><table><tr><td>a</td><td>b</td></tr></table><p>after</p>");
        assert_eq!(out, "before\n\n| a | b |\n| --- | --- |\n\nafter");
    }

    #[test]
    fn aria_table() {
        let out = md("<div role=\"table\"><div role=\"row\"><div role=\"columnheader\">H1</div><div role=\"columnheader\">H2</div></div><div role=\"row\"><div role=\"cell\">a</div><div role=\"cell\">b</div></div></div>");
        assert_eq!(out, "| H1 | H2 |\n| --- | --- |\n| a | b |");
    }

    #[test]
    fn div_grid_table_and_card_grid() {
        let out = md("<div><div><div>a</div><div>b</div></div><div><div>c</div><div>d</div></div></div>");
        assert_eq!(out, "| a | b |\n| --- | --- |\n| c | d |");
        let cards = md("<div><div><div><h3>T</h3><p>x</p></div><div>y</div></div><div><div><h3>U</h3></div><div>z</div></div></div>");
        assert!(!cards.contains("---") || cards.contains("# "), "{cards}");
        assert!(!cards.contains('|'), "{cards}");
    }

    #[test]
    fn table_in_scroll_wrapper_and_caption() {
        let out = md("<div style=\"overflow:auto\"><div><table><caption>Cap</caption><tr><td>a</td><td>b</td></tr></table></div></div>");
        assert_eq!(out, "Cap\n\n| a | b |\n| --- | --- |");
    }

    #[test]
    fn render_grid_pads_and_has_one_delimiter() {
        let g = TableGrid { rows: vec![vec!["x".into()], vec!["a".into(), "b".into()]], has_header: false };
        assert_eq!(render_grid(&g), "| x |  |\n| --- | --- |\n| a | b |");
    }
}
