//! Clipboard HTML fixture suite (task 9.3).
//!
//! Each `tests/fixtures/clipboard_html/<name>.html` is raw clipboard bytes (CF_HTML header
//! included) and `<name>.md` is the exact expected Markdown. A fixture without its `.md`
//! fails the test.
//!
//! To regenerate expected files after an intended converter change, run with
//! `RECALLOS_BLESS_FIXTURES=1` and review every changed `.md` by hand before committing.

use super::convert::html_to_markdown;
use crate::capture::cf_html::extract_fragment;
use std::path::PathBuf;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("clipboard_html")
}

#[test]
fn clipboard_html_fixtures_convert_exactly() {
    let dir = fixture_dir();
    let bless = std::env::var_os("RECALLOS_BLESS_FIXTURES").is_some();
    let mut names: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("fixture folder {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .collect();
    names.sort();
    assert!(names.len() >= 8, "expected at least 8 fixtures, found {}", names.len());

    let mut failures = Vec::new();
    for html_path in names {
        let raw = std::fs::read(&html_path).unwrap();
        let fragment = extract_fragment(&raw).expect("fixture has content");
        let got = html_to_markdown(&fragment);
        let md_path = html_path.with_extension("md");
        if bless {
            std::fs::write(&md_path, &got).unwrap();
            continue;
        }
        match std::fs::read_to_string(&md_path) {
            Ok(want) if want == got => {}
            Ok(want) => failures.push(format!(
                "{}: output differs\n--- want\n{want}\n--- got\n{got}",
                html_path.display()
            )),
            Err(_) => failures.push(format!("{}: missing matching .md file", html_path.display())),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
