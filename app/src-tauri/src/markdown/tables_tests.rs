//! Table unit tests (Req 2.16, 3.1 to 3.5, 3.8 to 3.11, 3.14). These add cases beyond the
//! inline tests in `tables.rs`.

use super::convert::html_to_markdown as md;

#[test]
fn complete_table_with_header_keeps_header_and_body() {
    let out = md("<table><thead><tr><th>Name</th><th>Qty</th></tr></thead><tbody><tr><td>pen</td><td>3</td></tr><tr><td>ink</td><td>5</td></tr></tbody></table>");
    assert_eq!(out, "| Name | Qty |\n| --- | --- |\n| pen | 3 |\n| ink | 5 |");
}

#[test]
fn partial_selection_without_header_promotes_first_row_once() {
    // A selection starting in the body: no thead, no th.
    let out = md("<table><tbody><tr><td>r2a</td><td>r2b</td></tr><tr><td>r3a</td><td>r3b</td></tr></tbody></table>");
    assert_eq!(out, "| r2a | r2b |\n| --- | --- |\n| r3a | r3b |");
    assert_eq!(out.matches("r2a").count(), 1);
    assert_eq!(out.matches("---").count(), 2);
}

#[test]
fn column_subset_keeps_only_selected_columns() {
    let out = md("<table><tbody><tr><td>b1</td><td>c1</td></tr><tr><td>b2</td><td>c2</td></tr></tbody></table>");
    assert_eq!(out, "| b1 | c1 |\n| --- | --- |\n| b2 | c2 |");
}

#[test]
fn two_cell_selection_is_a_table() {
    let out = md("<table><tr><td>left</td><td>right</td></tr></table>");
    assert_eq!(out, "| left | right |\n| --- | --- |");
}

#[test]
fn two_cells_in_one_column_is_a_table() {
    let out = md("<table><tr><td>top</td></tr><tr><td>bottom</td></tr></table>");
    assert_eq!(out, "| top |\n| --- |\n| bottom |");
}

#[test]
fn single_cell_is_plain_text_without_pipes() {
    let out = md("<table><tbody><tr><td><b>solo</b></td></tr></tbody></table>");
    assert_eq!(out, "**solo**");
    assert!(!out.contains('|'));
}

#[test]
fn cells_without_text_produce_no_table() {
    assert_eq!(md("<table><tr><td></td><td>  </td></tr><tr><td></td><td></td></tr></table>"), "");
    // Only one cell has text: plain text, not a table.
    assert_eq!(md("<table><tr><td></td><td>x</td></tr></table>"), "x");
}

#[test]
fn surrounding_text_is_separated_by_one_blank_line() {
    let out = md("<p>intro</p><table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table><p>outro</p>");
    assert_eq!(out, "intro\n\n| a | b |\n| --- | --- |\n| c | d |\n\noutro");
    assert!(!out.contains("\n\n\n"));
}

#[test]
fn colspan_repeats_text_across_columns() {
    let out = md("<table><tr><th colspan=\"2\">Group</th></tr><tr><td>x</td><td>y</td></tr></table>");
    assert_eq!(out, "| Group | Group |\n| --- | --- |\n| x | y |");
}

#[test]
fn rowspan_repeats_text_down_rows() {
    let out = md("<table><tr><td>h1</td><td>h2</td></tr><tr><td rowspan=\"2\">tall</td><td>a</td></tr><tr><td>b</td></tr></table>");
    assert_eq!(out, "| h1 | h2 |\n| --- | --- |\n| tall | a |\n| tall | b |");
}

#[test]
fn rowspan_past_the_last_row_is_clipped() {
    let out = md("<table><tr><td rowspan=\"5\">t</td><td>a</td></tr><tr><td>b</td></tr></table>");
    assert_eq!(out, "| t | a |\n| --- | --- |\n| t | b |");
}

#[test]
fn aria_table_with_header_roles() {
    let html = "<div role=\"table\">\
        <div role=\"row\"><span role=\"columnheader\">K</span><span role=\"columnheader\">V</span></div>\
        <div role=\"row\"><span role=\"cell\">one</span><span role=\"cell\">1</span></div>\
        <div role=\"row\"><span role=\"cell\">two</span><span role=\"cell\">2</span></div></div>";
    assert_eq!(md(html), "| K | V |\n| --- | --- |\n| one | 1 |\n| two | 2 |");
}

#[test]
fn aria_grid_role_is_a_table() {
    let html = "<div role=\"grid\"><div role=\"row\"><div role=\"gridcell\">a</div><div role=\"gridcell\">b</div></div></div>";
    assert_eq!(md(html), "| a | b |\n| --- | --- |");
}

#[test]
fn div_grid_of_equal_rows_is_a_table() {
    let html = "<div class=\"grid\">\
        <div class=\"r\"><div>Name</div><div>Age</div></div>\
        <div class=\"r\"><div>Ann</div><div>31</div></div>\
        <div class=\"r\"><div>Bo</div><div>27</div></div></div>";
    assert_eq!(md(html), "| Name | Age |\n| --- | --- |\n| Ann | 31 |\n| Bo | 27 |");
}

#[test]
fn css_grid_of_unrelated_cards_makes_no_table() {
    // Design open question 2: cards hold block content, so the grid heuristic must refuse.
    let html = "<div style=\"display:grid\">\
        <div><div><h3>Card one</h3><p>About one.</p></div><div><h3>Card two</h3><p>About two.</p></div></div>\
        <div><div><h3>Card three</h3><p>About three.</p></div><div><h3>Card four</h3><p>About four.</p></div></div></div>";
    let out = md(html);
    assert!(!out.contains('|'), "{out}");
    assert!(!out.contains("---"), "{out}");
    for t in ["Card one", "About two.", "Card three", "About four."] {
        assert!(out.contains(t), "missing {t}: {out}");
    }
}

#[test]
fn flat_cards_with_uneven_counts_make_no_table() {
    let html = "<div><div><div>a</div><div>b</div></div><div><div>c</div></div></div>";
    assert!(!md(html).contains('|'));
}

#[test]
fn table_inside_scroll_wrapper_converts_normally() {
    let html = "<div style=\"overflow-x:auto;max-width:100%\"><div class=\"inner\"><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table></div></div>";
    assert_eq!(md(html), "| A | B |\n| --- | --- |\n| 1 | 2 |");
}

#[test]
fn table_inside_scroll_wrapper_keeps_surrounding_text() {
    let html = "<p>x</p><div style=\"overflow:auto\"><table><tr><td>a</td><td>b</td></tr></table></div><p>y</p>";
    assert_eq!(md(html), "x\n\n| a | b |\n| --- | --- |\n\ny");
}
