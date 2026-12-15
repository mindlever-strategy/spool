//! Image snippet items: saving a prepared PNG as an Item.

use crate::db::{self, NewCapture};
use crate::images::{self, PreparedImage};
use rusqlite::Connection;
use std::path::Path;

#[cfg(test)]
#[path = "image_items_tests.rs"]
mod image_items_tests;

pub const IMAGE_REF_SCHEME: &str = "recall-image:";
/// Longest note (in characters) an image item accepts.
pub const MAX_NOTE_CHARS: usize = 5_000;
/// Approved wording (ui-approvals/capture-popup.md).
pub const NOTE_TOO_LONG: &str = "Note is too long. The limit is 5,000 characters.";

/// Markdown reference stored as the content of an image item.
pub fn image_ref(file_name: &str) -> String {
    format!("![Image]({IMAGE_REF_SCHEME}{file_name})")
}

#[derive(Debug, Clone, Default)]
pub struct ImageMeta {
    pub note: String,
    pub source_app: String,
    pub source_title: String,
    pub project_id: Option<i64>,
    pub ai_status: String,
}

/// Title `Image YYYY-MM-DD HH:mm` in the local time zone.
fn image_title() -> String {
    chrono::Local::now().format("Image %Y-%m-%d %H:%M").to_string()
}

/// Saves a prepared image. Returns `(item id, duplicate)`. A duplicate (same pixels) writes no
/// file and only merges the note into the existing item. Otherwise the PNG is written first,
/// then the item and its image row are inserted in one transaction; if that fails the file is
/// removed again.
pub fn commit_image(
    conn: &Connection,
    images_dir: &Path,
    prepared: &PreparedImage,
    meta: &ImageMeta,
) -> Result<(i64, bool), String> {
    if meta.note.chars().count() > MAX_NOTE_CHARS {
        return Err(NOTE_TOO_LONG.to_string());
    }
    if let Some(id) = db::find_image_duplicate_in(conn, &prepared.pixel_hash, meta.project_id).map_err(|e| e.to_string())? {
        db::merge_note_into_item(conn, id, &meta.note).map_err(|e| e.to_string())?;
        return Ok((id, true));
    }

    let file_name = images::new_file_name();
    images::write_atomic(images_dir, &file_name, &prepared.png_bytes).map_err(|e| e.to_string())?;

    match insert_rows(conn, &file_name, prepared, meta) {
        Ok(id) => Ok((id, false)),
        Err(e) => {
            let _ = images::delete_checked(images_dir, &file_name);
            Err(e.to_string())
        }
    }
}

fn insert_rows(
    conn: &Connection,
    file_name: &str,
    prepared: &PreparedImage,
    meta: &ImageMeta,
) -> rusqlite::Result<i64> {
    let mut source_app = meta.source_app.clone();
    if !meta.source_title.is_empty() {
        let friendly = crate::capture::friendly_source(&meta.source_app, &meta.source_title);
        if !friendly.is_empty() {
            source_app = friendly;
        }
    }
    let capture = NewCapture {
        content: image_ref(file_name),
        note: meta.note.trim().to_string(),
        kind: String::new(),
        source_app,
        source_title: meta.source_title.clone(),
        source_url: String::new(),
        project_id: meta.project_id,
        title: image_title(),
    };
    let ai_status = if meta.ai_status.is_empty() { "off" } else { meta.ai_status.as_str() };
    let tx = conn.unchecked_transaction()?;
    let id = db::insert_capture(&tx, &capture, ai_status)?;
    db::insert_item_image(
        &tx,
        id,
        file_name,
        &prepared.pixel_hash,
        i64::from(prepared.width),
        i64::from(prepared.height),
        0,
    )?;
    tx.commit()?;
    Ok(id)
}
