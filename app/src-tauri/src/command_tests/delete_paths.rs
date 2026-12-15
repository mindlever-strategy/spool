//! Delete paths remove image files (task 14.2).

use super::{file_count, png, Env};
use crate::images::ImageFormatHint;
use crate::{
    db, decide_dropped_image, delete_item_in, delete_library_in, remember_drop, save_dropped_image_in,
    undo_drop_in, SaveResult,
};
use std::sync::Mutex;

fn drop_image(env: &Env, seed: u8) -> SaveResult {
    let d = decide_dropped_image(&env.dir, png(5, 5, seed), None);
    save_dropped_image_in(&env.conn, &env.dir, false, d, None, Default::default()).unwrap()
}

fn file_of(env: &Env, id: i64) -> String {
    db::get_item(&env.conn, id).unwrap().unwrap().images[0].file_name.clone()
}

#[test]
fn deleting_an_image_item_removes_its_file() {
    let env = Env::new("del-one");
    let saved = drop_image(&env, 1);
    let name = file_of(&env, saved.id);
    assert!(env.images_dir().join(&name).is_file());
    assert_eq!(delete_item_in(&env.conn, &env.images_dir(), saved.id).unwrap(), 0);
    assert!(db::get_item(&env.conn, saved.id).unwrap().is_none());
    assert!(!env.images_dir().join(&name).exists());
}

#[test]
fn a_file_referenced_by_another_item_is_kept() {
    let env = Env::new("del-shared");
    let a = drop_image(&env, 2);
    let name = file_of(&env, a.id);
    // A second item that uses the same file, inserted directly.
    let b = db::insert_capture(&env.conn, &db::NewCapture { content: "other".into(), ..Default::default() }, "off").unwrap();
    db::insert_item_image(&env.conn, b, &name, "hash", 5, 5, 0).unwrap();

    delete_item_in(&env.conn, &env.images_dir(), a.id).unwrap();
    assert!(env.images_dir().join(&name).is_file(), "Req 4.15: still used by item {b}");
    delete_item_in(&env.conn, &env.images_dir(), b).unwrap();
    assert!(!env.images_dir().join(&name).exists());
}

#[test]
fn delete_library_empties_the_images_folder_after_the_backup() {
    let env = Env::new("del-lib");
    drop_image(&env, 3);
    drop_image(&env, 4);
    std::fs::write(env.images_dir().join("leftover.tmp"), b"x").unwrap();
    assert_eq!(file_count(&env.images_dir()), 3);

    assert_eq!(delete_library_in(&env.conn, &env.dir).unwrap(), 0);
    assert_eq!(file_count(&env.images_dir()), 0);
    let rows: i64 = env.conn.query_row("SELECT COUNT(*) FROM item_images", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0);
    let backups = std::fs::read_dir(&env.dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains("before-delete"))
        .count();
    assert!(backups >= 1, "backup exists");
}

#[test]
fn undo_of_an_image_drop_removes_the_item_and_its_file() {
    let env = Env::new("undo");
    let last = Mutex::new(None);
    let saved = drop_image(&env, 5);
    remember_drop(&last, &saved);
    let name = file_of(&env, saved.id);

    let id = last.lock().unwrap().take().unwrap();
    assert_eq!(undo_drop_in(&env.conn, &env.images_dir(), id).unwrap(), 0);
    assert!(db::get_item(&env.conn, saved.id).unwrap().is_none());
    assert!(!env.images_dir().join(&name).exists());
    let events: i64 = env.conn.query_row("SELECT COUNT(*) FROM events WHERE item_id = ?1 AND kind = 'capture'", [saved.id], |r| r.get(0)).unwrap();
    assert_eq!(events, 0);
}

#[test]
fn undo_never_touches_a_pre_existing_duplicate() {
    let env = Env::new("undo-dup");
    let last = Mutex::new(None);
    let first = drop_image(&env, 6);
    *last.lock().unwrap() = None; // the earlier drop is no longer the last one
    let again = drop_image(&env, 6);
    assert!(again.duplicate && again.id == first.id);
    remember_drop(&last, &again);
    assert_eq!(*last.lock().unwrap(), None, "a duplicate is never remembered for undo");
    assert!(db::get_item(&env.conn, first.id).unwrap().is_some());
    assert_eq!(file_count(&env.images_dir()), 1);
}

#[test]
fn decoding_needs_no_hint_for_png() {
    // Guard for the drop path: PNG bytes decode with the Unknown hint.
    let p = crate::images::prepare_image(&png(2, 2, 7), ImageFormatHint::Unknown);
    assert!(p.is_ok());
}
