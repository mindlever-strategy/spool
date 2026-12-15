//! Property and unit tests for image file names and file I/O.

use super::names::*;
use proptest::prelude::*;
use std::fs;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("recallos_names_t_{tag}_{}", new_file_name()));
    fs::create_dir_all(&d).unwrap();
    d
}

const GOOD: &str = "0123456789abcdef0123456789abcdef.png";

fn reference_valid(s: &str) -> bool {
    // Independent restatement of ^[0-9a-f]{32}\.png$
    match s.strip_suffix(".png") {
        Some(stem) => {
            stem.chars().count() == 32
                && stem.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        }
        None => false,
    }
}

fn hostile_name() -> impl Strategy<Value = String> {
    let hex32 = "[0-9a-f]{32}";
    prop_oneof![
        hex32.prop_map(|h| format!("../{h}.png")),
        hex32.prop_map(|h| format!("a/{h}.png")),
        hex32.prop_map(|h| format!("a\\{h}.png")),
        hex32.prop_map(|h| format!("C:{h}.png")),
        "[0-9A-F]{32}".prop_map(|h| format!("{h}.png")),
        "[0-9a-f]{31}".prop_map(|h| format!("{h}.png")),
        "[0-9a-f]{33}".prop_map(|h| format!("{h}.png")),
        hex32.prop_map(|h| format!("{h}.png ")),
        hex32.prop_map(|h| format!("{h}.png\0")),
        hex32.prop_map(|h| format!("{h}.PNG")),
        hex32.prop_map(|h| format!("{h}.jpg")),
        hex32.prop_map(|h| format!(" {h}.png")),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    // Feature: rich-markdown-capture, Property 8: Image file-name validation accepts only generated names
    // **Validates: Requirements 9.11**
    #[test]
    fn arbitrary_strings_match_the_exact_pattern(s in any::<String>()) {
        prop_assert_eq!(is_valid_file_name(&s), reference_valid(&s));
    }

    // Feature: rich-markdown-capture, Property 8: Image file-name validation accepts only generated names
    // **Validates: Requirements 9.11**
    #[test]
    fn hostile_names_are_rejected(s in hostile_name()) {
        prop_assert!(!is_valid_file_name(&s), "{:?}", s);
    }

    // Feature: rich-markdown-capture, Property 8: Image file-name validation accepts only generated names
    // **Validates: Requirements 9.11**
    #[test]
    fn well_formed_names_are_accepted(h in "[0-9a-f]{32}") {
        let name = format!("{h}.png");
        prop_assert!(is_valid_file_name(&name));
    }

    // Feature: rich-markdown-capture, Property 8: Image file-name validation accepts only generated names
    // **Validates: Requirements 9.11**
    #[test]
    fn generated_names_always_validate(_i in 0..200u32) {
        prop_assert!(is_valid_file_name(&new_file_name()));
    }
}

#[test]
fn thousand_generated_names_are_unique_and_valid() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..1000 {
        let n = new_file_name();
        assert!(is_valid_file_name(&n));
        assert!(seen.insert(n));
    }
}

#[test]
fn targeted_hostile_names_are_rejected() {
    assert!(is_valid_file_name(GOOD));
    for bad in [
        "",
        "..",
        "../0123456789abcdef0123456789abcdef.png",
        "a/0123456789abcdef0123456789abcdef.png",
        "a\\0123456789abcdef0123456789abcdef.png",
        "C:0123456789abcdef0123456789abcdef.png",
        "0123456789ABCDEF0123456789abcdef.png",
        "0123456789abcdef0123456789abcde.png",
        "0123456789abcdef0123456789abcdef0.png",
        "0123456789abcdef0123456789abcdef.png ",
        "0123456789abcdef0123456789abcdef.PNG",
        "0123456789abcdef0123456789abcdef.png\0",
    ] {
        assert!(!is_valid_file_name(bad), "{bad:?}");
    }
}

#[test]
fn second_write_fails_and_first_file_stays_intact() {
    let dir = temp_dir("second");
    let name = new_file_name();
    write_atomic(&dir, &name, b"first").unwrap();
    assert!(matches!(
        write_atomic(&dir, &name, b"second"),
        Err(ImageError::Io(_))
    ));
    assert_eq!(read_checked(&dir, &name).unwrap(), b"first");
    // Only the original file remains: no temp file left behind.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn failed_write_leaves_no_temp_and_no_final_file() {
    // The "images dir" is a regular file, so the write cannot succeed.
    let dir = temp_dir("failed");
    let blocker = dir.join("not_a_dir");
    fs::write(&blocker, b"x").unwrap();
    let name = new_file_name();
    assert!(write_atomic(&blocker, &name, b"data").is_err());
    let entries: Vec<_> = fs::read_dir(&dir).unwrap().collect();
    assert_eq!(entries.len(), 1, "only the blocker file should exist");
    assert!(blocker.is_file());

    // A directory squatting on the final name also fails cleanly.
    let images = dir.join("images");
    fs::create_dir_all(images.join(&name)).unwrap();
    assert!(write_atomic(&images, &name, b"data").is_err());
    let names: Vec<_> = fs::read_dir(&images)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec![name]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_creates_missing_folder() {
    let dir = temp_dir("mkdir");
    let images = dir.join("nested").join("images");
    let name = new_file_name();
    write_atomic(&images, &name, b"png").unwrap();
    assert_eq!(read_checked(&images, &name).unwrap(), b"png");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn read_with_invalid_name_never_opens_a_decoy() {
    let dir = temp_dir("decoy");
    // Decoys that a sloppy join would reach.
    fs::write(dir.join("secret.txt"), b"decoy").unwrap();
    fs::write(dir.join("x"), b"decoy").unwrap();
    let outer = dir.join("sub");
    fs::create_dir_all(&outer).unwrap();
    for bad in ["secret.txt", "x", "../secret.txt", "..\\secret.txt", ""] {
        assert!(
            matches!(read_checked(&outer, bad), Err(ImageError::InvalidName)),
            "{bad:?}"
        );
        assert!(
            matches!(read_checked(&dir, bad), Err(ImageError::InvalidName)),
            "{bad:?}"
        );
    }
    // Decoys untouched.
    assert_eq!(fs::read(dir.join("secret.txt")).unwrap(), b"decoy");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn delete_with_invalid_name_leaves_decoy_and_missing_is_ok() {
    let dir = temp_dir("del");
    fs::write(dir.join("keep.txt"), b"decoy").unwrap();
    assert!(matches!(
        delete_checked(&dir, "keep.txt"),
        Err(ImageError::InvalidName)
    ));
    assert!(dir.join("keep.txt").exists());
    delete_checked(&dir, GOOD).unwrap();
    let _ = fs::remove_dir_all(&dir);
}
