//! Unit tests for `commit_image` (task 13.2).

use super::*;
use crate::command_tests::{file_count, png, Env};
use crate::images::{is_valid_file_name, prepare_image, ImageFormatHint};

fn prepared(seed: u8) -> PreparedImage {
    prepare_image(&png(4, 3, seed), ImageFormatHint::Png).unwrap()
}

#[test]
fn created_item_has_one_image_row_a_valid_file_and_the_reference_as_content() {
    let env = Env::new("img-ok");
    let imgs = env.images_dir();
    let p = prepared(1);
    let meta = ImageMeta {
        source_app: "chrome.exe".into(),
        source_title: "Chart - ChatGPT".into(),
        ..Default::default()
    };
    let (id, dup) = commit_image(&env.conn, &imgs, &p, &meta).unwrap();
    assert!(!dup);
    let item = db::get_item(&env.conn, id).unwrap().unwrap();
    assert_eq!(item.images.len(), 1);
    let name = &item.images[0].file_name;
    assert!(is_valid_file_name(name));
    assert_eq!(item.content, image_ref(name));
    assert_eq!(item.content, format!("![Image](recall-image:{name})"));
    assert_eq!((item.images[0].width, item.images[0].height), (4, 3));
    assert_eq!(item.source_app, "ChatGPT", "same friendly source as text items (Req 4.6)");

    // The stored PNG decodes to the same pixels.
    let stored = std::fs::read(imgs.join(name)).unwrap();
    let again = prepare_image(&stored, ImageFormatHint::Png).unwrap();
    assert_eq!(again.pixel_hash, p.pixel_hash);
    assert_eq!(file_count(&imgs), 1);
}

#[test]
fn title_is_image_followed_by_local_date_and_time() {
    let env = Env::new("img-title");
    let (id, _) = commit_image(&env.conn, &env.images_dir(), &prepared(2), &ImageMeta::default()).unwrap();
    let title = db::get_item(&env.conn, id).unwrap().unwrap().title;
    // "Image YYYY-MM-DD HH:mm"
    let rest = title.strip_prefix("Image ").expect(&title);
    assert_eq!(rest.len(), 16, "{title}");
    let b = rest.as_bytes();
    for (i, c) in b.iter().enumerate() {
        match i {
            4 | 7 => assert_eq!(*c, b'-', "{title}"),
            10 => assert_eq!(*c, b' ', "{title}"),
            13 => assert_eq!(*c, b':', "{title}"),
            _ => assert!(c.is_ascii_digit(), "{title}"),
        }
    }
    assert!(chrono::NaiveDateTime::parse_from_str(rest, "%Y-%m-%d %H:%M").is_ok(), "{title}");
}

#[test]
fn duplicate_writes_no_file_returns_the_first_item_and_appends_the_note_once() {
    let env = Env::new("img-dup");
    let imgs = env.images_dir();
    let p = prepared(3);
    let (first, _) = commit_image(&env.conn, &imgs, &p, &ImageMeta::default()).unwrap();
    let meta = ImageMeta { note: "same chart".into(), ..Default::default() };
    for _ in 0..2 {
        let (id, dup) = commit_image(&env.conn, &imgs, &p, &meta).unwrap();
        assert!(dup);
        assert_eq!(id, first);
    }
    assert_eq!(file_count(&imgs), 1);
    assert_eq!(db::get_item(&env.conn, first).unwrap().unwrap().note, "same chart");
}

#[test]
fn note_limit_is_5000_characters_and_checked_before_any_write() {
    let env = Env::new("img-note");
    let imgs = env.images_dir();
    let long = ImageMeta { note: "é".repeat(5001), ..Default::default() };
    assert_eq!(commit_image(&env.conn, &imgs, &prepared(4), &long).unwrap_err(), NOTE_TOO_LONG);
    assert!(!imgs.exists(), "nothing written");
    let ok = ImageMeta { note: "é".repeat(5000), ..Default::default() };
    assert!(commit_image(&env.conn, &imgs, &prepared(4), &ok).is_ok());
}

#[test]
fn database_failure_removes_the_written_file() {
    let env = Env::new("img-dbfail");
    let imgs = env.images_dir();
    env.conn
        .execute_batch("CREATE TRIGGER fail_img BEFORE INSERT ON item_images BEGIN SELECT RAISE(ABORT, 'x'); END;")
        .unwrap();
    assert!(commit_image(&env.conn, &imgs, &prepared(5), &ImageMeta::default()).is_err());
    assert_eq!(file_count(&imgs), 0);
    let n: i64 = env.conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "no item references a missing file (Req 4.9)");
}

#[test]
fn unwritable_images_folder_creates_no_item_and_no_partial_file() {
    let env = Env::new("img-wfail");
    // A file where the images folder should be makes every write fail.
    let imgs = env.images_dir();
    std::fs::write(&imgs, b"x").unwrap();
    assert!(commit_image(&env.conn, &imgs, &prepared(6), &ImageMeta::default()).is_err());
    let n: i64 = env.conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
    let stray = std::fs::read_dir(&env.dir).unwrap().filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp")).count();
    assert_eq!(stray, 0);
}
