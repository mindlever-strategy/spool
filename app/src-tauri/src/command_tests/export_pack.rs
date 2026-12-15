//! Export, Copy for AI and copy (task 16.5). Clipboard writes go through an injected setter,
//! so no test touches the real clipboard.

use super::{png, Env};
use crate::{
    context_pack_in, copy_project_in, db, decide_dropped_image, export_library_in, save_dropped_image_in,
    store_capture_in, use_item_in, ClipOut, CmdResult,
};
use std::path::PathBuf;

fn image_item(env: &Env, seed: u8) -> (i64, String) {
    let d = decide_dropped_image(&env.dir, png(4, 4, seed), None);
    let id = save_dropped_image_in(&env.conn, &env.dir, false, d, None, Default::default()).unwrap().id;
    let name = db::get_item(&env.conn, id).unwrap().unwrap().images[0].file_name.clone();
    (id, name)
}

fn text_item(env: &Env, content: &str, project: Option<i64>) -> i64 {
    let cap = db::NewCapture { content: content.into(), project_id: project, ..Default::default() };
    store_capture_in(&env.conn, false, cap, "hotkey").unwrap().id
}

fn export(env: &Env, dest: &PathBuf, stamp: &str) -> crate::ExportReport {
    let items = db::all_captured(&env.conn).unwrap();
    let projects = db::list_projects(&env.conn).unwrap();
    export_library_in(&items, &projects, &env.images_dir(), dest, stamp).unwrap()
}

/// Records every clipboard write, or fails each one.
struct FakeClipboard {
    writes: Vec<ClipOut>,
    fail: bool,
}

impl FakeClipboard {
    fn ok() -> Self {
        FakeClipboard { writes: Vec::new(), fail: false }
    }
    fn failing() -> Self {
        FakeClipboard { writes: Vec::new(), fail: true }
    }
    fn setter(&mut self) -> impl FnMut(ClipOut) -> CmdResult<()> + '_ {
        move |out| {
            if self.fail {
                return Err("clipboard busy".into());
            }
            self.writes.push(out);
            Ok(())
        }
    }
}

fn events(env: &Env, kind: &str) -> i64 {
    env.conn.query_row("SELECT COUNT(*) FROM events WHERE kind = ?1", [kind], |r| r.get(0)).unwrap()
}

#[test]
fn export_copies_images_and_rewrites_references() {
    let env = Env::new("exp-img");
    let (id, name) = image_item(&env, 1);
    text_item(&env, "## Notes\n\n- keep *raw* `markdown`", None);
    let dest = env.dir.join("out");
    let r = export(&env, &dest, "2026-12-10-100000");
    assert!(r.missing_images.is_empty());

    let copied = dest.join("images").join(&name);
    assert_eq!(std::fs::read(&copied).unwrap(), std::fs::read(env.images_dir().join(&name)).unwrap());
    let md = std::fs::read_to_string(&r.md_path).unwrap();
    assert!(md.contains(&format!("![Image](images/{name})")), "{md}");
    assert!(!md.contains("recall-image:"), "{md}");
    assert!(md.contains("## Notes\n\n- keep *raw* `markdown`"), "raw Markdown unchanged");

    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&r.json_path).unwrap()).unwrap();
    let entry = json.as_array().unwrap().iter().find(|v| v["id"] == id).unwrap();
    assert_eq!(entry["exported_images"][0]["file_name"], name.as_str());
    assert_eq!(entry["exported_images"][0]["path"], format!("images/{name}"));
}

#[test]
fn second_export_to_the_same_folder_leaves_the_first_one_byte_identical() {
    let env = Env::new("exp-twice");
    let (_, name) = image_item(&env, 2);
    let dest = env.dir.join("out");
    let first = export(&env, &dest, "2026-12-10-100000");
    let snapshot = |p: &PathBuf| std::fs::read(p).unwrap();
    let (md1, js1, img1) = (snapshot(&first.md_path), snapshot(&first.json_path), snapshot(&dest.join("images").join(&name)));

    text_item(&env, "added later", None);
    let second = export(&env, &dest, "2026-12-10-100000");
    assert_ne!(second.md_path, first.md_path);
    assert_eq!(snapshot(&first.md_path), md1);
    assert_eq!(snapshot(&first.json_path), js1);
    assert_eq!(snapshot(&dest.join("images").join(&name)), img1);
}

#[test]
fn an_unreadable_image_is_reported_and_everything_else_is_exported() {
    let env = Env::new("exp-missing");
    let (gone_id, gone) = image_item(&env, 3);
    let (_, kept) = image_item(&env, 4);
    std::fs::remove_file(env.images_dir().join(&gone)).unwrap();
    text_item(&env, "still exported", None);
    let dest = env.dir.join("out");
    let r = export(&env, &dest, "s");
    assert_eq!(r.missing_images, vec![(gone_id, gone.clone())]);
    assert!(dest.join("images").join(&kept).is_file());
    let md = std::fs::read_to_string(&r.md_path).unwrap();
    assert!(md.contains(&format!("recall-image:{gone}")), "unrewritten reference kept");
    assert!(md.contains("still exported"));
}

#[test]
fn copy_for_ai_replaces_images_with_their_title_and_no_bytes() {
    let env = Env::new("pack-img");
    let (id, name) = image_item(&env, 5);
    let title = db::get_item(&env.conn, id).unwrap().unwrap().title;
    let mut clip = FakeClipboard::ok();
    let md = context_pack_in(&env.conn, &[id], &mut clip.setter()).unwrap();
    assert!(md.contains(&format!("[image: {title}]")), "{md}");
    assert!(!md.contains("recall-image") && !md.contains(&name) && !md.contains("base64"), "{md}");
    assert!(md.contains(" · ") || !md.contains('Â'), "no double-encoded separator");
    assert_eq!(clip.writes, vec![ClipOut::Text(md)]);
    assert_eq!(events(&env, "context_pack"), 1);
}

#[test]
fn an_untitled_item_gets_a_plain_one_line_heading() {
    let env = Env::new("pack-title");
    let id = text_item(&env, "# Word heading test\n\nPlain line with **bold** words.\n\n1\\. First", None);
    let row = text_item(&env, "| Step | Owner |\n| --- | --- |", None);
    let blank = text_item(&env, "```\n```\n\n> `my_var` is set", None);
    let mut clip = FakeClipboard::ok();
    let md = context_pack_in(&env.conn, &[id, row, blank], &mut clip.setter()).unwrap();
    assert!(md.contains("\n## Word heading test\n_"), "{md}");
    assert!(md.contains("\n## Step Owner\n_"), "{md}");
    assert!(md.contains("\n## my_var is set\n_"), "{md}");
    assert!(!md.contains("## #"), "{md}");
}

#[test]
fn fences_stay_balanced_around_content_with_long_backtick_runs() {
    let env = Env::new("pack-fence");
    let content = "Intro\n\n````js\nconst s = \"```\";\n````\n\nafter";
    let id = text_item(&env, content, None);
    let mut clip = FakeClipboard::ok();
    let md = context_pack_in(&env.conn, &[id], &mut clip.setter()).unwrap();
    assert!(md.contains(&format!("`````markdown\n{content}\n`````")), "{md}");
    // Plain text items are written as before, without a wrapper.
    let plain = text_item(&env, "just words", None);
    let md = context_pack_in(&env.conn, &[plain], &mut clip.setter()).unwrap();
    assert!(md.trim_end().ends_with("just words"), "{md}");
    assert!(!md.contains("```"));
}

#[test]
fn failed_clipboard_write_returns_an_error_and_logs_nothing() {
    let env = Env::new("pack-fail");
    let pid = db::create_project(&env.conn, "Alpha").unwrap().id;
    let id = text_item(&env, "x", Some(pid));
    let mut clip = FakeClipboard::failing();
    assert!(context_pack_in(&env.conn, &[id], &mut clip.setter()).is_err());
    assert!(copy_project_in(&env.conn, pid, &mut clip.setter()).is_err());
    assert!(use_item_in(&env.conn, &env.images_dir(), id, "copy", &mut clip.setter()).is_err());
    assert_eq!(events(&env, "context_pack"), 0, "Req 13.8");
    assert_eq!(events(&env, "retrieval"), 0, "Req 6.8");
}

#[test]
fn use_item_copies_raw_markdown_unchanged() {
    let env = Env::new("copy-md");
    let content = "# Title\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n**bold**  ";
    let id = text_item(&env, content, None);
    let mut clip = FakeClipboard::ok();
    use_item_in(&env.conn, &env.images_dir(), id, "copy", &mut clip.setter()).unwrap();
    assert_eq!(clip.writes, vec![ClipOut::Text(content.into())]);
    assert_eq!(events(&env, "retrieval"), 1);
}

#[test]
fn use_item_copies_an_image_only_item_as_image_data() {
    let env = Env::new("copy-img");
    let (id, _) = image_item(&env, 6);
    let mut clip = FakeClipboard::ok();
    use_item_in(&env.conn, &env.images_dir(), id, "copy", &mut clip.setter()).unwrap();
    let expected = image::load_from_memory(&png(4, 4, 6)).unwrap().to_rgba8();
    assert_eq!(clip.writes, vec![ClipOut::Image { width: 4, height: 4, rgba: expected.into_raw() }]);
}

#[test]
fn copy_project_lists_oldest_first_and_counts_items() {
    let env = Env::new("proj");
    let pid = db::create_project(&env.conn, "Beta").unwrap().id;
    text_item(&env, "first", Some(pid));
    text_item(&env, "second", Some(pid));
    let mut clip = FakeClipboard::ok();
    assert_eq!(copy_project_in(&env.conn, pid, &mut clip.setter()).unwrap(), 2);
    let ClipOut::Text(md) = &clip.writes[0] else { panic!() };
    assert!(md.starts_with("# Context: Beta"));
    assert!(md.find("first").unwrap() < md.find("second").unwrap());
}
