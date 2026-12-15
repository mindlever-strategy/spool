//! Tests for what the MCP tools rely on: any-word search and edit history.
//! Every test uses its own temp folder; nothing touches the real library.

use super::*;

fn fresh() -> Connection {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("recallos-mcpdb-{}-{nanos}-{n}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    open(&d.join("recallos.db")).unwrap()
}

fn cap(text: &str) -> NewCapture {
    NewCapture { content: text.into(), ..Default::default() }
}

fn ids(hits: &[SearchHit]) -> Vec<i64> {
    hits.iter().map(|h| h.item.id).collect()
}

fn version_count(conn: &Connection, id: i64) -> i64 {
    conn.query_row("SELECT count(*) FROM item_versions WHERE item_id = ?1", [id], |r| r.get(0)).unwrap()
}

// ---- any-word search ----

#[test]
fn any_query_drops_stopwords_and_ors_the_rest() {
    let q = fts_query_any("What did I decide about SampleCo pricing?").unwrap();
    assert_eq!(q, "\"decide\" OR \"SampleCo\" OR \"pricing\"");
}

#[test]
fn any_query_of_only_stopwords_keeps_them() {
    assert_eq!(fts_query_any("what is it").unwrap(), "\"what\" OR \"is\" OR \"it\"");
}

#[test]
fn any_query_of_nothing_is_none() {
    assert_eq!(fts_query_any("   "), None);
    assert_eq!(fts_query_any("?!"), None);
}

#[test]
fn a_question_finds_a_note_that_matches_only_some_of_its_words() {
    let conn = fresh();
    let id = insert_capture(&conn, &cap("SampleCo pricing: 399 rupees a month for Pro"), "off").unwrap();
    insert_capture(&conn, &cap("Demo Local launches in Pune"), "off").unwrap();
    let all = search_with(&conn, "What did I decide about SampleCo pricing", false, Scope::Everything, 5, MatchMode::All).unwrap();
    assert!(all.is_empty(), "all-words matching misses a question");
    let any = search_with(&conn, "What did I decide about SampleCo pricing", false, Scope::Everything, 5, MatchMode::Any).unwrap();
    assert_eq!(ids(&any), vec![id]);
}

#[test]
fn a_note_matching_more_words_ranks_first() {
    let conn = fresh();
    let weak = insert_capture(&conn, &cap("pricing page copy"), "off").unwrap();
    let strong = insert_capture(&conn, &cap("SampleCo pricing decision: Pro costs 399"), "off").unwrap();
    let hits = search_with(&conn, "SampleCo pricing decision", false, Scope::Everything, 5, MatchMode::Any).unwrap();
    assert_eq!(ids(&hits), vec![strong, weak]);
}

#[test]
fn any_search_respects_project_scope() {
    let conn = fresh();
    let p = create_project(&conn, "SampleCo").unwrap();
    let mut c = cap("pricing is 399");
    c.project_id = Some(p.id);
    let inside = insert_capture(&conn, &c, "off").unwrap();
    insert_capture(&conn, &cap("pricing of the other thing"), "off").unwrap();
    let hits = search_with(&conn, "pricing", false, Scope::Project(p.id), 5, MatchMode::Any).unwrap();
    assert_eq!(ids(&hits), vec![inside]);
}

#[test]
fn hostile_any_queries_do_not_error() {
    let conn = fresh();
    insert_capture(&conn, &cap("something"), "off").unwrap();
    for q in ["\"", "AND OR NOT", "a*b", "(", "NEAR(", "col:val", "'; DROP TABLE items;--", "\u{0}"] {
        search_with(&conn, q, true, Scope::Everything, 5, MatchMode::Any).unwrap();
    }
}

// ---- edit history ----

#[test]
fn an_edit_that_changes_text_keeps_the_old_version() {
    let conn = fresh();
    let id = insert_capture(&conn, &cap("first wording"), "off").unwrap();
    update_item_by(&conn, id, &ItemPatch { content: Some("second wording".into()), ..Default::default() }, "Claude Code (MCP)").unwrap();
    let (old, by): (String, String) = conn
        .query_row("SELECT content, edited_by FROM item_versions WHERE item_id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!((old.as_str(), by.as_str()), ("first wording", "Claude Code (MCP)"));
    assert_eq!(get_item(&conn, id).unwrap().unwrap().content, "second wording");
}

#[test]
fn favoriting_or_saving_unchanged_text_makes_no_version() {
    let conn = fresh();
    let id = insert_capture(&conn, &cap("same"), "off").unwrap();
    update_item(&conn, id, &ItemPatch { favorite: Some(true), ..Default::default() }).unwrap();
    update_item(&conn, id, &ItemPatch { content: Some("same".into()), tags: Some("".into()), ..Default::default() }).unwrap();
    assert_eq!(version_count(&conn, id), 0);
}

#[test]
fn only_the_newest_twenty_versions_are_kept() {
    let conn = fresh();
    let id = insert_capture(&conn, &cap("v0"), "off").unwrap();
    for i in 1..=25 {
        update_item(&conn, id, &ItemPatch { content: Some(format!("v{i}")), ..Default::default() }).unwrap();
    }
    assert_eq!(version_count(&conn, id), VERSIONS_KEPT);
    let oldest: String = conn
        .query_row("SELECT content FROM item_versions WHERE item_id = ?1 ORDER BY id LIMIT 1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(oldest, "v5");
}

#[test]
fn deleting_an_item_or_the_library_removes_its_versions() {
    let conn = fresh();
    let a = insert_capture(&conn, &cap("a one"), "off").unwrap();
    let b = insert_capture(&conn, &cap("b one"), "off").unwrap();
    for id in [a, b] {
        update_item(&conn, id, &ItemPatch { content: Some(format!("edited {id}")), ..Default::default() }).unwrap();
    }
    delete_item(&conn, a).unwrap();
    assert_eq!(version_count(&conn, a), 0);
    assert_eq!(version_count(&conn, b), 1);
    delete_library(&conn).unwrap();
    let left: i64 = conn.query_row("SELECT count(*) FROM item_versions", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

#[test]
fn version_4_is_added_to_a_version_3_database() {
    let conn = fresh();
    conn.execute_batch("DROP TABLE item_versions; PRAGMA user_version = 3;").unwrap();
    let mut conn = conn;
    run_migrations(&mut conn, MIGRATIONS).unwrap();
    assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
    let n: i64 = conn.query_row("SELECT count(*) FROM item_versions", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}
