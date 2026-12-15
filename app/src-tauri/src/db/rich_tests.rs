//! Migration and database tests for rich Markdown capture (tasks.md 3.5).
//! Every test uses its own temp folder; nothing touches the real library.

use super::*;
use proptest::prelude::*;

fn rand_suffix() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
}

fn temp_db(name: &str) -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("recallos-rich-{name}-{}-{}-{n}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&d).unwrap();
    d.join("recallos.db")
}

fn backups_in(db: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(db.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().contains(".bak-"))
        .collect()
}

fn fresh() -> Connection {
    open(&temp_db("fresh")).unwrap()
}

fn cap(text: &str) -> NewCapture {
    NewCapture { content: text.into(), ..Default::default() }
}

fn ids(hits: &[SearchHit]) -> Vec<i64> {
    hits.iter().map(|h| h.item.id).collect()
}

fn found(conn: &Connection, q: &str) -> Vec<i64> {
    ids(&search(conn, q, true, Scope::Everything, 1000).unwrap())
}

const HEX: &str = "0123456789abcdef0123456789abcdef";
const IMG_A: &str = "0123456789abcdef0123456789abcdef.png";
const IMG_B: &str = "fedcba9876543210fedcba9876543210.png";

// ---- migration from version 2 (Req 7.1, 7.2, 7.4, 7.8, 10.8) ----

#[test]
fn version_2_database_upgrades_without_losing_anything() {
    let p = temp_db("v2");
    let contents = [
        String::new(),
        "héllo wörld 日本語 🦓 zebra".to_string(),
        format!("see ![x](recall-image:{HEX}.png) giraffe"),
        "plain\n\ttext   with   spacing".to_string(),
    ];
    let hashes_before: Vec<(i64, String)>;
    {
        let mut conn = Connection::open(&p).unwrap();
        conn.execute_batch(BASELINE).unwrap();
        run_migrations(&mut conn, &MIGRATIONS[..2]).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 2);
        for c in &contents {
            conn.execute("INSERT INTO items (content, created_at, updated_at) VALUES (?1, 't', 't')", [c]).unwrap();
            let id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO capture_hashes (item_id, hash) VALUES (?1, ?2)",
                params![id, content_hash(c)],
            )
            .unwrap();
        }
        hashes_before = conn
            .prepare("SELECT item_id, hash FROM capture_hashes ORDER BY item_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(hashes_before.len(), contents.len());
    }
    let conn = open(&p).unwrap();
    assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
    assert_eq!(backups_in(&p).len(), 1, "a backup is made before upgrading");

    for (i, c) in contents.iter().enumerate() {
        let (got, upd): (String, String) = conn
            .query_row("SELECT content, updated_at FROM items WHERE id = ?1", [i as i64 + 1], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(got.as_bytes(), c.as_bytes(), "content is byte-identical");
        assert_eq!(upd, "t");
    }
    let n: i64 = conn.query_row("SELECT count(*) FROM item_images", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "no image rows are invented");
    let hashes_after: Vec<(i64, String)> = conn
        .prepare("SELECT item_id, hash FROM capture_hashes ORDER BY item_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(hashes_after, hashes_before, "capture_hashes rows are unchanged");

    // Old content is still searchable, image references are not.
    assert_eq!(found(&conn, "zebra"), vec![2]);
    assert_eq!(found(&conn, "giraffe"), vec![3]);
    assert!(found(&conn, HEX).is_empty());
}

#[test]
fn running_the_new_migration_twice_is_harmless() {
    let p = temp_db("twice");
    let mut conn = open(&p).unwrap();
    insert_capture(&conn, &cap("keep zebra"), "off").unwrap();
    conn.execute_batch("PRAGMA user_version = 2;").unwrap();
    run_migrations(&mut conn, MIGRATIONS).unwrap();
    assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
    assert_eq!(found(&conn, "zebra").len(), 1);
}

// ---- cascade and file names (Req 7.9, 7.10) ----

#[test]
fn deleting_an_item_removes_its_image_rows() {
    let conn = fresh();
    let a = insert_capture(&conn, &cap("one"), "off").unwrap();
    let b = insert_capture(&conn, &cap("two"), "off").unwrap();
    insert_item_image(&conn, a, IMG_A, "h1", 1, 1, 0).unwrap();
    insert_item_image(&conn, a, IMG_B, "h2", 1, 1, 1).unwrap();
    insert_item_image(&conn, b, IMG_A, "h1", 1, 1, 0).unwrap();
    delete_item(&conn, a).unwrap();
    let rows: i64 = conn.query_row("SELECT count(*) FROM item_images WHERE item_id = ?1", [a], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0);
    let rest: i64 = conn.query_row("SELECT count(*) FROM item_images", [], |r| r.get(0)).unwrap();
    assert_eq!(rest, 1, "the other item keeps its row");
}

#[test]
fn stored_file_names_have_no_directory_component() {
    let conn = fresh();
    let id = insert_capture(&conn, &cap("x"), "off").unwrap();
    for bad in ["../a.png", "a/b.png", "a\\b.png", "C:\\x.png", "/abs.png", "..", "", "name.png", &format!("{HEX}.png/"), &format!("sub/{HEX}.png")] {
        assert!(insert_item_image(&conn, id, bad, "h", 1, 1, 0).is_err(), "{bad:?} must be refused");
    }
    insert_item_image(&conn, id, IMG_A, "h", 1, 1, 0).unwrap();
    for name in all_image_file_names(&conn).unwrap() {
        assert!(!name.contains('/') && !name.contains('\\') && !name.contains(':'));
        assert_eq!(Path::new(&name).file_name().unwrap().to_string_lossy(), name);
    }
}

// ---- search (Req 6.2, 6.3, 6.4) ----

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    // Req 6.2: a Markdown item is found by a body word of 1 to 200 characters.
    #[test]
    fn markdown_item_is_found_by_a_body_word(word in "[a-z]{1,200}") {
        let conn = fresh();
        let content = format!("# Heading\n\n- first **bold** item\n\nbody {word} tail\n\n| a | b |\n|---|---|\n| 1 | 2 |");
        let id = insert_capture(&conn, &cap(&content), "off").unwrap();
        let hits = found(&conn, &word);
        prop_assert!(hits.contains(&id), "word of {} chars not found", word.len());
    }

    // Req 6.3: image references are never searchable, whole or in 8-character fragments.
    #[test]
    fn image_reference_names_are_never_searchable(hex in "[0-9a-f]{32}", at in 0usize..=24) {
        let conn = fresh();
        let content = format!("before ![shot](recall-image:{hex}.png) after");
        let id = insert_capture(&conn, &cap(&content), "off").unwrap();
        prop_assert!(!found(&conn, &hex).contains(&id));
        prop_assert!(!found(&conn, &hex[at..at + 8]).contains(&id));
        let with_ext = format!("{}.png", hex);
        prop_assert!(!found(&conn, &with_ext).contains(&id));
        prop_assert!(found(&conn, "before").contains(&id), "the surrounding words stay searchable");
        // Still true after an edit that keeps the reference.
        update_item(&conn, id, &ItemPatch { content: Some(format!("{content} more")), ..Default::default() }).unwrap();
        prop_assert!(!found(&conn, &hex[at..at + 8]).contains(&id));
        prop_assert!(found(&conn, "more").contains(&id));
    }
}

#[test]
fn every_8_character_fragment_of_an_image_name_finds_nothing() {
    let conn = fresh();
    let id = insert_capture(&conn, &cap(&format!("![x](recall-image:{HEX}.png)")), "off").unwrap();
    insert_item_image(&conn, id, IMG_A, "h", 1, 1, 0).unwrap();
    assert!(found(&conn, HEX).is_empty());
    for at in 0..=HEX.len() - 8 {
        assert!(found(&conn, &HEX[at..at + 8]).is_empty(), "fragment at {at}");
    }
}

#[test]
fn image_item_is_found_by_title_note_and_a_single_tag() {
    let conn = fresh();
    let id = insert_capture(
        &conn,
        &NewCapture {
            title: "Quokka diagram".into(),
            note: "wombat remark".into(),
            ..cap(&format!("![x](recall-image:{HEX}.png)"))
        },
        "off",
    )
    .unwrap();
    insert_item_image(&conn, id, IMG_A, "h", 4, 4, 0).unwrap();
    update_item(&conn, id, &ItemPatch { tags: Some("platypus".into()), ..Default::default() }).unwrap();
    for q in ["quokka", "wombat", "platypus"] {
        let hits = search(&conn, q, true, Scope::Everything, 10).unwrap();
        assert_eq!(ids(&hits), vec![id], "{q}");
        assert_eq!(hits[0].item.images.len(), 1);
    }
    assert!(found(&conn, HEX).is_empty());
}

#[test]
fn hostile_queries_still_do_not_error() {
    let conn = fresh();
    insert_capture(&conn, &cap(&format!("body ![x](recall-image:{HEX}.png)")), "off").unwrap();
    let long = "a".repeat(200);
    for q in ["\"", "AND OR NOT", "a*b", "(", "c++ -x", "   ", "NEAR(", "col:val", "![x](recall-image:", "content_index:x", "\u{0}", &long, "recall-image:", "'; DROP TABLE items;--"] {
        search(&conn, q, true, Scope::Everything, 5).unwrap();
    }
}

// ---- duplicate detection (Req 10.1, 10.2, 10.3) ----

fn spacing() -> impl Strategy<Value = String> {
    proptest::collection::vec(prop_oneof![Just(' '), Just('\t'), Just('\n'), Just('\r'), Just('\u{2003}'), Just('\u{a0}')], 1..6)
        .prop_map(|v| v.into_iter().collect())
}

fn words() -> impl Strategy<Value = Vec<String>> {
    proptest::collection::vec("[A-Za-z0-9#*_`()!.\\-é日]{1,8}", 1..12)
}

fn join_with(ws: &[String], seps: &[String]) -> String {
    let mut s = String::new();
    for (i, w) in ws.iter().enumerate() {
        s.push_str(w);
        if i + 1 < ws.len() {
            s.push_str(&seps[i % seps.len()]);
        }
    }
    s
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    // Feature: rich-markdown-capture, Property 11: Whitespace-normalized duplicate detection is stable under spacing changes
    // **Validates: Requirements 10.1**
    #[test]
    fn whitespace_normalized_duplicate_detection_is_stable_under_spacing_changes(
        ws in words(),
        seps_a in proptest::collection::vec(spacing(), 1..4),
        seps_b in proptest::collection::vec(spacing(), 1..4),
        lead_a in prop_oneof![Just(String::new()), spacing()],
        trail_a in prop_oneof![Just(String::new()), spacing()],
        lead_b in prop_oneof![Just(String::new()), spacing()],
        trail_b in prop_oneof![Just(String::new()), spacing()],
    ) {
        let a = format!("{lead_a}{}{trail_a}", join_with(&ws, &seps_a));
        let b = format!("{lead_b}{}{trail_b}", join_with(&ws, &seps_b));
        prop_assert_eq!(content_hash(&a), content_hash(&b));

        let conn = fresh();
        let id = insert_capture(&conn, &cap(&a), "off").unwrap();
        prop_assert_eq!(find_duplicate(&conn, &b).unwrap(), Some(id));
        let (again, dup) = insert_or_find_capture(&conn, &cap(&b), "off").unwrap();
        prop_assert!(dup);
        prop_assert_eq!(again, id);
    }
}

#[test]
fn the_same_markdown_saved_twice_reports_a_duplicate() {
    let conn = fresh();
    let md = "# Title\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n";
    let (a, dup_a) = insert_or_find_capture(&conn, &cap(md), "off").unwrap();
    assert!(!dup_a);
    let (b, dup_b) = insert_or_find_capture(&conn, &cap(md), "off").unwrap();
    assert_eq!((b, dup_b), (a, true));
    let n: i64 = conn.query_row("SELECT count(*) FROM items", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

#[test]
fn plain_text_equal_to_an_existing_capture_is_a_duplicate() {
    let conn = fresh();
    let md = "A plain sentence with no Markdown at all";
    let (a, _) = insert_or_find_capture(&conn, &cap(md), "off").unwrap();
    let (b, dup) = insert_or_find_capture(&conn, &cap(&format!("  {md}\n")), "off").unwrap();
    assert_eq!((b, dup), (a, true));
    let (c, dup) = insert_or_find_capture(&conn, &cap("A different sentence"), "off").unwrap();
    assert!(!dup);
    assert_ne!(c, a);
}
