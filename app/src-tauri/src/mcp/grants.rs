//! Local capability grants. Client-supplied MCP names are never identities.
//! The helper receives a locator. Only a SHA-256 verifier goes into the database.
use crate::{AppState, db, util::LockExt};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::State;

pub const DENIED: &str = "Connection unavailable. Pair this app with a project in RecallOS Settings.";

pub fn digest(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Serialize)]
pub struct ConnectionInfo {
    pub id: String,
    pub label: String,
    pub project_id: i64,
    pub project_name: String,
    pub can_write: bool,
    pub last_seen: Option<String>,
}

fn info(r: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionInfo> {
    Ok(ConnectionInfo {
        id: r.get(0)?,
        label: r.get(1)?,
        project_id: r.get(2)?,
        project_name: r.get(3)?,
        can_write: r.get(4)?,
        last_seen: r.get(5)?,
    })
}

const SELECT: &str = "SELECT g.id, g.label, p.id, p.name, g.can_write, g.last_seen
                      FROM mcp_grants g JOIN projects p ON g.project_id=p.id";

pub fn lookup(db: &Connection, key: &str) -> Result<ConnectionInfo, String> {
    db.query_row(&format!("{SELECT} WHERE g.digest=?1"), [key], info)
        .optional()
        .map_err(|_| DENIED.to_string())?
        .ok_or_else(|| DENIED.to_string())
}

pub fn record(db: &Connection, id: &str, secret: &str, label: &str, project: i64, write: bool) -> Result<(), String> {
    db.execute(
        "INSERT INTO mcp_grants(id, digest, label, project_id, can_write)
        VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, digest(secret), label, project, write],
    )
    .map_err(|_| "Could not create connection. Check that the project still exists.".to_string())?;
    Ok(())
}

fn credential(id: &str) -> Result<keyring::Entry, String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DENIED.into());
    }
    keyring::Entry::new("com.recallos.app.mcp", id).map_err(|_| "Windows Credential Manager unavailable.".into())
}

#[tauri::command]
pub fn list_connections(state: State<AppState>) -> Result<Vec<ConnectionInfo>, String> {
    let db = state.db.lock_safe();
    let mut stmt = db
        .prepare(&format!("{SELECT} ORDER BY g.rowid DESC"))
        .map_err(crate::err)?;
    let rows = stmt.query_map([], info).map_err(crate::err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(crate::err)
}

#[tauri::command]
pub fn pair_connection(state: State<AppState>, label: String, project: i64, write: bool) -> Result<String, String> {
    let access = state.config.lock_safe().mcp_access;
    if !access.is_on()
        || (write && !access.allows_write())
        || !matches!(label.as_str(), "Claude Code" | "Claude Desktop" | "Codex")
    {
        return Err("Check AI access and the selected client.".into());
    }
    let id = format!("{:032x}", rand::random::<u128>());
    let secret = format!("{:032x}{:032x}", rand::random::<u128>(), rand::random::<u128>());
    let entry = credential(&id)?;
    entry
        .set_password(&secret)
        .map_err(|_| "Windows could not store this connection.".to_string())?;
    if let Err(e) = record(&state.db.lock_safe(), &id, &secret, &label, project, write) {
        let _ = entry.delete_credential();
        return Err(e);
    }
    Ok(id)
}

#[tauri::command]
pub fn revoke_connection(state: State<AppState>, id: String) -> Result<(), String> {
    let entry = credential(&id)?;
    let deleted = state
        .db
        .lock_safe()
        .execute("DELETE FROM mcp_grants WHERE id=?1", [&id])
        .map_err(crate::err)?;
    if deleted == 1 {
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => (),
            Err(_) => return Err("Revoked. Remove its unused credential from Windows Credential Manager.".into()),
        }
    }
    Ok(())
}

pub fn mark_connected(conn: &Connection, key: &str) -> bool {
    conn.execute(
        "UPDATE mcp_grants SET last_seen=?1 WHERE digest=?2",
        params![db::now(), key],
    )
    .ok()
        == Some(1)
}
