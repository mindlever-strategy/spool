//! Note history is available to the local library only, never over MCP.
use crate::{AppState, db, err, util::LockExt};
use rusqlite::{Connection, params};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

#[derive(Serialize)]
pub struct Version {
    id: i64,
    content: String,
    title: String,
    summary: String,
    note: String,
    tags: String,
    edited_at: String,
    edited_by: String,
}

fn versions(db: &Connection, id: i64) -> Result<Vec<Version>, String> {
    let mut stmt = db
        .prepare(
            "SELECT id, content, title, summary, note, tags, edited_at, edited_by
           FROM item_versions WHERE item_id=?1 ORDER BY id DESC LIMIT 20",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map([id], |r| {
            Ok(Version {
                id: r.get(0)?,
                content: r.get(1)?,
                title: r.get(2)?,
                summary: r.get(3)?,
                note: r.get(4)?,
                tags: r.get(5)?,
                edited_at: r.get(6)?,
                edited_by: r.get(7)?,
            })
        })
        .map_err(err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(err)
}

fn restore(db: &Connection, item: i64, version: i64, expected_latest: i64) -> Result<(), String> {
    let tx = db.unchecked_transaction().map_err(err)?;
    let latest: Option<i64> = tx
        .query_row(
            "SELECT MAX(id) FROM item_versions WHERE item_id=?1",
            [item],
            |r| r.get(0),
        )
        .map_err(err)?;
    if latest != Some(expected_latest) {
        return Err("The note changed. Reopen its version history and try again.".into());
    }
    let patch = tx
        .query_row(
            "SELECT content, title, summary, note, tags FROM item_versions
         WHERE item_id=?1 AND id=?2",
            params![item, version],
            |r| {
                Ok(db::ItemPatch {
                    content: Some(r.get(0)?),
                    title: Some(r.get(1)?),
                    summary: Some(r.get(2)?),
                    note: Some(r.get(3)?),
                    tags: Some(r.get(4)?),
                    ..Default::default()
                })
            },
        )
        .map_err(|_| "This version is no longer available.".to_string())?;
    // Preserve project membership, permissions, favorite state and attached images.
    db::update_item_by(&tx, item, &patch, "Local restore").map_err(err)?;
    tx.commit().map_err(err)
}

#[tauri::command]
pub fn list_versions(state: State<AppState>, id: i64) -> Result<Vec<Version>, String> {
    versions(&state.db.lock_safe(), id)
}

#[tauri::command]
pub fn restore_version(
    app: AppHandle,
    state: State<AppState>,
    id: i64,
    version: i64,
    latest: i64,
) -> Result<(), String> {
    restore(&state.db.lock_safe(), id, version, latest)?;
    let _ = app.emit("items-changed", id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restoring_is_reversible_and_scoped_to_one_note() {
        let db = db::open(std::path::Path::new(":memory:")).unwrap();
        let mut notes = Vec::new();
        for word in ["Original", "Other"] {
            let id = db::insert_capture(
                &db,
                &db::NewCapture {
                    content: word.into(),
                    ..Default::default()
                },
                "off",
            )
            .unwrap();
            db::update_item_by(
                &db,
                id,
                &db::ItemPatch {
                    content: Some("Revised".into()),
                    ..Default::default()
                },
                "Codex",
            )
            .unwrap();
            notes.push((id, versions(&db, id).unwrap()[0].id));
        }
        let (id, v) = notes[0];
        assert!(restore(&db, id, notes[1].1, v).is_err());
        restore(&db, id, v, v).unwrap();
        assert_eq!(db::get_item(&db, id).unwrap().unwrap().content, "Original");
        assert_eq!(db::find_duplicate(&db, "Original").unwrap(), Some(id));
        let vs = versions(&db, id).unwrap();
        assert_eq!(vs[0].content, "Revised");
        assert!(restore(&db, id, v, v).is_err());
        restore(&db, id, vs[0].id, vs[0].id).unwrap();
        assert_eq!(db::get_item(&db, id).unwrap().unwrap().content, "Revised");
    }
}
