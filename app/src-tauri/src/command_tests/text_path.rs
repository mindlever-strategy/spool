//! Text path through the save commands (task 12.2): drop and Shift+drop conversion, storage,
//! duplicates and the converter-failure log line.

use super::Env;
use crate::db::{self, NewCapture};
use crate::markdown::fallback::{COMPONENT_SANITIZE, FAIL_STAGE, MAX_HTML_BYTES};
use crate::{convert_text, dropped_capture, store_capture_in};

fn drop_save(env: &Env, text: &str, html: Option<&str>) -> crate::SaveResult {
    let cap = dropped_capture(&env.dir, text, html, None, None, ("chrome.exe".into(), "Chat - ChatGPT".into()));
    store_capture_in(&env.conn, false, cap, "drop").unwrap()
}

fn content(env: &Env, id: i64) -> String {
    db::get_item(&env.conn, id).unwrap().unwrap().content
}

#[test]
fn markdown_capture_is_stored_as_converted_text() {
    let env = Env::new("md");
    let saved = drop_save(&env, "Title\nitem", Some("<h2>Title</h2><ul><li><b>item</b></li></ul>"));
    assert!(!saved.duplicate);
    assert_eq!(content(&env, saved.id), "## Title\n\n- **item**");
    let item = db::get_item(&env.conn, saved.id).unwrap().unwrap();
    assert_eq!(item.source_app, "ChatGPT", "friendly source label (Req 14.1)");
}

#[test]
fn cf_html_payload_is_unwrapped_before_conversion() {
    let env = Env::new("cfhtml");
    let raw = crate::capture::clipboard::build_cf_html("<p><em>wrapped</em></p>");
    let raw = String::from_utf8(raw[..raw.len() - 1].to_vec()).unwrap();
    let saved = drop_save(&env, "wrapped", Some(&raw));
    assert_eq!(content(&env, saved.id), "*wrapped*");
}

#[test]
fn same_answer_twice_is_a_duplicate_and_merges_the_note() {
    let env = Env::new("dup");
    let html = "<p>Use <code>cargo</code> to build.</p>";
    let first = drop_save(&env, "Use cargo to build.", Some(html));
    let second = drop_save(&env, "Use cargo to build.", Some(html));
    assert!(second.duplicate);
    assert_eq!(second.id, first.id);

    // Whitespace-only differences hash the same (Req 10.1).
    assert_eq!(db::content_hash("Use `cargo`  to\nbuild."), db::content_hash("Use `cargo` to build."));

    // A typed note on the repeat is merged once (Req 10.7).
    let with_note = NewCapture { content: content(&env, first.id), note: "check later".into(), ..Default::default() };
    for _ in 0..2 {
        let r = store_capture_in(&env.conn, false, with_note.clone(), "hotkey").unwrap();
        assert!(r.duplicate && r.id == first.id);
    }
    assert_eq!(db::get_item(&env.conn, first.id).unwrap().unwrap().note, "check later");
}

#[test]
fn plain_text_equal_to_an_existing_item_is_a_duplicate() {
    let env = Env::new("plaindup");
    let a = drop_save(&env, "same words here", None);
    let b = drop_save(&env, "same   words\nhere", None);
    assert!(b.duplicate && b.id == a.id, "Req 10.3");
}

#[test]
fn plain_text_only_input_is_stored_unchanged() {
    let env = Env::new("plain");
    let text = "  # not a heading?\n- keep *this*  \n";
    let saved = drop_save(&env, text, None);
    assert_eq!(content(&env, saved.id), text, "every character kept (Req 8.1, 8.7)");
}

#[test]
fn oversize_html_stores_plain_text() {
    let env = Env::new("big");
    let mut html = String::from("<p>");
    while html.len() <= MAX_HTML_BYTES {
        html.push_str("lots ");
    }
    let saved = drop_save(&env, "the plain version", Some(&html));
    assert_eq!(content(&env, saved.id), "the plain version");
}

#[test]
fn blank_html_capture_stores_plain_text() {
    let env = Env::new("blank");
    let saved = drop_save(&env, "visible plain", Some("<div><button>Copy</button></div>"));
    assert_eq!(content(&env, saved.id), "visible plain");
}

#[test]
fn blank_everything_saves_nothing() {
    let env = Env::new("empty");
    let cap = dropped_capture(&env.dir, "  ", Some("<div></div>"), None, None, Default::default());
    assert_eq!(cap.content, "");
    assert_eq!(store_capture_in(&env.conn, false, cap, "drop").unwrap_err(), "Nothing to save");
}

#[test]
fn forced_converter_failure_logs_the_component_and_no_input() {
    let env = Env::new("fail");
    let secret = "CONFIDENTIAL-ANSWER-TEXT";
    FAIL_STAGE.with(|f| f.set(Some(COMPONENT_SANITIZE)));
    let converted = convert_text(&env.dir, secret, Some(&format!("<p>{secret}</p>")));
    FAIL_STAGE.with(|f| f.set(None));
    assert_eq!(converted.text, secret);
    assert!(converted.plain_text_fallback);
    let log = env.debug_log();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("capture: sanitize failed, saved as plain text"), "{log}");
    assert!(!log.contains(secret) && !log.contains("<p>"), "{log}");
}

#[test]
fn shift_drop_payload_carries_the_fallback_flag() {
    let env = Env::new("flag");
    assert!(convert_text(&env.dir, "plain", None).plain_text_fallback);
    assert!(!convert_text(&env.dir, "x", Some("<b>x</b>")).plain_text_fallback);
    assert!(!convert_text(&env.dir, "", None).plain_text_fallback);
}
