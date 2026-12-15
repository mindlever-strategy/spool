//! Local SQLite store: knowledge items, a full-text index and a usage log.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub fn now() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Why the library could not be opened. The message is shown to the user as is.
#[derive(Debug)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError(e.to_string())
    }
}

/// Tables as first released. Every statement is IF NOT EXISTS, so this is safe on any database.
/// Anything added later goes in MIGRATIONS instead.
const BASELINE: &str = r#"
        CREATE TABLE IF NOT EXISTS items (
            id            INTEGER PRIMARY KEY,
            content       TEXT NOT NULL,
            note          TEXT NOT NULL DEFAULT '',
            kind          TEXT NOT NULL DEFAULT 'Auto',
            title         TEXT NOT NULL DEFAULT '',
            summary       TEXT NOT NULL DEFAULT '',
            tags          TEXT NOT NULL DEFAULT '',
            source_app    TEXT NOT NULL DEFAULT '',
            source_title  TEXT NOT NULL DEFAULT '',
            source_url    TEXT NOT NULL DEFAULT '',
            origin        TEXT NOT NULL DEFAULT 'capture',
            external_id   TEXT UNIQUE,
            prompt        TEXT NOT NULL DEFAULT '',
            favorite      INTEGER NOT NULL DEFAULT 0,
            ai_status     TEXT NOT NULL DEFAULT 'none',
            ai_error      TEXT NOT NULL DEFAULT '',
            ai_fields     TEXT NOT NULL DEFAULT '',
            created_at    TEXT NOT NULL,
            updated_at    TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS items_origin_created ON items(origin, created_at);
        CREATE INDEX IF NOT EXISTS items_ai_status ON items(ai_status);

        CREATE VIRTUAL TABLE IF NOT EXISTS items_fts USING fts5(
            title, summary, content, note, tags, prompt, source_title,
            content='items', content_rowid='id', tokenize='porter unicode61'
        );

        CREATE TRIGGER IF NOT EXISTS items_ai AFTER INSERT ON items BEGIN
            INSERT INTO items_fts(rowid, title, summary, content, note, tags, prompt, source_title)
            VALUES (new.id, new.title, new.summary, new.content, new.note, new.tags, new.prompt, new.source_title);
        END;
        CREATE TRIGGER IF NOT EXISTS items_ad AFTER DELETE ON items BEGIN
            INSERT INTO items_fts(items_fts, rowid, title, summary, content, note, tags, prompt, source_title)
            VALUES ('delete', old.id, old.title, old.summary, old.content, old.note, old.tags, old.prompt, old.source_title);
        END;
        CREATE TRIGGER IF NOT EXISTS items_au AFTER UPDATE ON items BEGIN
            INSERT INTO items_fts(items_fts, rowid, title, summary, content, note, tags, prompt, source_title)
            VALUES ('delete', old.id, old.title, old.summary, old.content, old.note, old.tags, old.prompt, old.source_title);
            INSERT INTO items_fts(rowid, title, summary, content, note, tags, prompt, source_title)
            VALUES (new.id, new.title, new.summary, new.content, new.note, new.tags, new.prompt, new.source_title);
        END;

        CREATE TABLE IF NOT EXISTS events (
            id       INTEGER PRIMARY KEY,
            ts       TEXT NOT NULL,
            kind     TEXT NOT NULL,
            item_id  INTEGER,
            detail   TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX IF NOT EXISTS events_kind_ts ON events(kind, ts);

        CREATE TABLE IF NOT EXISTS projects (
            id          INTEGER PRIMARY KEY,
            name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
            color       TEXT NOT NULL,
            created_at  TEXT NOT NULL
        );
        "#;

type Migration = fn(&rusqlite::Transaction) -> rusqlite::Result<()>;

/// Schema changes after the first release, in order. Entry N takes the database from
/// user_version N-1 to N. Never edit or reorder an entry that has shipped; add a new one.
const MIGRATIONS: &[Migration] = &[
    // 1: items belong to a project; no project means the Inbox. Older databases already
    // got this column from the earlier unversioned migration, so check before adding.
    |tx| {
        let has_col = tx
            .prepare("SELECT 1 FROM pragma_table_info('items') WHERE name = 'project_id'")?
            .exists([])?;
        if !has_col {
            tx.execute_batch("ALTER TABLE items ADD COLUMN project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL;")?;
        }
        tx.execute_batch("CREATE INDEX IF NOT EXISTS items_project ON items(project_id, created_at);")
    },
    // 2: a fingerprint of each captured text, so saving the same text twice can be noticed.
    // Kept in its own table so this migration never updates `items`, which would fire the
    // search-index triggers for every row.
    |tx| {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS capture_hashes (
                 item_id INTEGER PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
                 hash    TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS capture_hashes_hash ON capture_hashes(hash);",
        )?;
        let rows: Vec<(i64, String)> = tx
            .prepare("SELECT id, content FROM items WHERE origin = 'capture'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut set = tx.prepare("INSERT OR REPLACE INTO capture_hashes (item_id, hash) VALUES (?1, ?2)")?;
        for (id, content) in rows {
            set.execute(params![id, content_hash(&content)])?;
        }
        Ok(())
    },
    // 3: rich Markdown capture. `content_index` is the text the search index sees: `content`
    // with image references removed, so a file name is never searchable. `item_images` lists
    // the PNG files of image items. The FTS table is rebuilt with `content_index` in place of
    // `content`, at the same column position (2), so the snippet() column index and the
    // bm25() weights in search() stay valid. Safe to run twice (every step is guarded).
    |tx| {
        let has_col = tx
            .prepare("SELECT 1 FROM pragma_table_info('items') WHERE name = 'content_index'")?
            .exists([])?;
        if !has_col {
            tx.execute_batch("ALTER TABLE items ADD COLUMN content_index TEXT NOT NULL DEFAULT '';")?;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS item_images (
                 id         INTEGER PRIMARY KEY,
                 item_id    INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
                 file_name  TEXT NOT NULL,
                 pixel_hash TEXT NOT NULL,
                 width      INTEGER NOT NULL,
                 height     INTEGER NOT NULL,
                 position   INTEGER NOT NULL DEFAULT 0,
                 created_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS item_images_item ON item_images(item_id, position);
             CREATE INDEX IF NOT EXISTS item_images_hash ON item_images(pixel_hash);
             DROP TRIGGER IF EXISTS items_ai;
             DROP TRIGGER IF EXISTS items_ad;
             DROP TRIGGER IF EXISTS items_au;",
        )?;
        // Only content_index changes, and the triggers are gone, so `content` and
        // `updated_at` stay as they were and the old index is not touched row by row.
        let rows: Vec<(i64, String)> = tx
            .prepare("SELECT id, content FROM items")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        {
            let mut set = tx.prepare("UPDATE items SET content_index = ?2 WHERE id = ?1")?;
            for (id, content) in rows {
                set.execute(params![id, crate::markdown::strip_image_refs(&content)])?;
            }
        }
        tx.execute_batch(
            "DROP TABLE IF EXISTS items_fts;
             CREATE VIRTUAL TABLE items_fts USING fts5(
                 title, summary, content_index, note, tags, prompt, source_title,
                 content='items', content_rowid='id', tokenize='porter unicode61'
             );
             CREATE TRIGGER items_ai AFTER INSERT ON items BEGIN
                 INSERT INTO items_fts(rowid, title, summary, content_index, note, tags, prompt, source_title)
                 VALUES (new.id, new.title, new.summary, new.content_index, new.note, new.tags, new.prompt, new.source_title);
             END;
             CREATE TRIGGER items_ad AFTER DELETE ON items BEGIN
                 INSERT INTO items_fts(items_fts, rowid, title, summary, content_index, note, tags, prompt, source_title)
                 VALUES ('delete', old.id, old.title, old.summary, old.content_index, old.note, old.tags, old.prompt, old.source_title);
             END;
             CREATE TRIGGER items_au AFTER UPDATE ON items BEGIN
                 INSERT INTO items_fts(items_fts, rowid, title, summary, content_index, note, tags, prompt, source_title)
                 VALUES ('delete', old.id, old.title, old.summary, old.content_index, old.note, old.tags, old.prompt, old.source_title);
                 INSERT INTO items_fts(rowid, title, summary, content_index, note, tags, prompt, source_title)
                 VALUES (new.id, new.title, new.summary, new.content_index, new.note, new.tags, new.prompt, new.source_title);
             END;
             INSERT INTO items_fts(items_fts) VALUES('rebuild');",
        )
    },
    // 4: edit history. Before an edit changes text, the old version is copied here, so an
    // edit made through an AI app (MCP) can be undone by hand. Rows go with their item
    // (ON DELETE CASCADE), so deleting an item or the whole library removes its history too.
    |tx| {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS item_versions (
                 id         INTEGER PRIMARY KEY,
                 item_id    INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
                 content    TEXT NOT NULL,
                 note       TEXT NOT NULL DEFAULT '',
                 title      TEXT NOT NULL DEFAULT '',
                 summary    TEXT NOT NULL DEFAULT '',
                 tags       TEXT NOT NULL DEFAULT '',
                 project_id INTEGER,
                 edited_at  TEXT NOT NULL,
                 edited_by  TEXT NOT NULL DEFAULT 'app'
             );
             CREATE INDEX IF NOT EXISTS item_versions_item ON item_versions(item_id, id);",
        )
    },
    // 5: search by meaning. `item_chunks` holds one vector per passage of a note;
    // `item_embeddings` says which version of the note (its updated_at) and which model they
    // came from, so a changed note or a new model is picked up again. Both go with their item.
    |tx| {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS item_embeddings (
                 item_id         INTEGER PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
                 item_updated_at TEXT NOT NULL,
                 model           TEXT NOT NULL,
                 embedded_at     TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS item_chunks (
                 id      INTEGER PRIMARY KEY,
                 item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
                 ord     INTEGER NOT NULL,
                 vec     BLOB NOT NULL
             );
             CREATE INDEX IF NOT EXISTS item_chunks_item ON item_chunks(item_id, ord);",
        )
    },
    // 6: project grants are invalidated on project deletion, even if an ID is reused.
    |tx| tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS mcp_grants (
            id TEXT PRIMARY KEY, digest TEXT NOT NULL UNIQUE, label TEXT NOT NULL,
            project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
            can_write INTEGER NOT NULL DEFAULT 0, last_seen TEXT
        );"
    ),
];

/// Text with every run of whitespace collapsed to one space, so copies that differ only in
/// spacing or line breaks count as the same.
fn normalize_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// FNV-1a over the normalized text. Not a security hash; it only narrows the search for a
/// duplicate, and find_duplicate compares the real text before trusting a match.
pub fn content_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in normalize_text(s).bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn set_content_hash(conn: &Connection, id: i64, content: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO capture_hashes (item_id, hash) VALUES (?1, ?2)",
        params![id, content_hash(content)],
    )?;
    Ok(())
}

/// Id of an already captured item with the same text (ignoring whitespace differences).
#[cfg(test)]
pub fn find_duplicate(conn: &Connection, content: &str) -> rusqlite::Result<Option<i64>> {
    find_duplicate_in(conn, content, None)
}

pub fn find_duplicate_in(conn: &Connection, content: &str, project: Option<i64>) -> rusqlite::Result<Option<i64>> {
    let wanted = normalize_text(content);
    let mut stmt = conn.prepare(
        "SELECT i.id, i.content FROM capture_hashes h JOIN items i ON i.id = h.item_id
         WHERE h.hash = ?1 AND i.origin = 'capture' AND i.project_id IS ?2 ORDER BY i.id",
    )?;
    let rows = stmt.query_map(params![content_hash(content), project], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (id, text) = row?;
        if normalize_text(&text) == wanted {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Removes every item, project and usage event, and compacts the file so the text is not left
/// behind in unused pages. Call backup_database first if a copy should be kept.
pub fn delete_library(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM mcp_grants; DELETE FROM item_images; DELETE FROM item_versions; DELETE FROM item_chunks; DELETE FROM item_embeddings; DELETE FROM items; DELETE FROM capture_hashes; DELETE FROM projects; DELETE FROM events;",
    )?;
    // The triggers keep the search index in step; this also drops anything left in it.
    conn.execute("INSERT INTO items_fts(items_fts) VALUES('rebuild')", [])?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    conn.execute_batch("VACUUM;")
}

/// Backups kept next to the database, newest first by modification time.
const BACKUPS_KEPT: usize = 3;

fn user_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// Copies the database file to `<name>.bak-<label>-<time>` and prunes old backups.
pub fn backup_database(conn: &Connection, path: &Path, label: &str) -> Result<(), DbError> {
    // Fold the write-ahead log into the main file so the copy is complete.
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    if busy != 0 {
        return Err(DbError("The library is busy. Close other readers and retry the backup.".into()));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "recallos.db".into());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let bak = path.with_file_name(format!("{name}.bak-{label}-{stamp}"));
    // Do not overwrite a backup made within the same second.
    let bak = if bak.exists() { path.with_file_name(format!("{name}.bak-{label}-{stamp}-{:016x}", rand::random::<u64>())) } else { bak };
    std::fs::copy(path, &bak).map_err(|e| DbError(format!("Could not back up the library before upgrading it: {e}")))?;
    let check = Connection::open_with_flags(&bak, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // Make the standalone copy self-contained before rotating older backups.
    check.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))?;
    let status: String = check.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if status != "ok" {
        return Err(DbError("Backup failed its integrity check. No changes were made.".into()));
    }
    drop(check);

    let prefix = format!("{name}.bak-");
    let mut backups: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(path.parent().unwrap_or(Path::new(".")))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| {
                    let file = e.file_name();
                    let n = file.to_string_lossy();
                    n.starts_with(&prefix) && !n.ends_with("-wal") && !n.ends_with("-shm") && !n.ends_with("-journal")
                })
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .collect()
        })
        .unwrap_or_default();
    backups.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in backups.into_iter().skip(BACKUPS_KEPT) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// Applies every migration newer than the database's user_version. Each runs in its own
/// transaction together with the version bump, so a failure leaves the previous version intact.
fn run_migrations(conn: &mut Connection, migrations: &[Migration]) -> Result<(), DbError> {
    let current = user_version(conn)?;
    for (i, migrate) in migrations.iter().enumerate() {
        let target = i as i64 + 1;
        if target <= current {
            continue;
        }
        let tx = conn.transaction()?;
        migrate(&tx).map_err(|e| DbError(format!("Upgrading the library to version {target} failed: {e}")))?;
        tx.execute_batch(&format!("PRAGMA user_version = {target};"))?;
        tx.commit()?;
    }
    Ok(())
}

/// Opens (and if needed creates or upgrades) the library database.
/// A database that fails the integrity check is never touched, replaced or recreated.
pub fn open(path: &Path) -> Result<Connection, DbError> {
    let existed = path.exists();
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;

    if existed {
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(DbError(format!(
                "The library file failed its integrity check ({check}). It was left as it is. \
                 If you have a backup (recallos.db.bak-*), copy it over recallos.db while RecallOS is closed."
            )));
        }
    }
    let has_data = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'items'", [], |r| r.get::<_, i64>(0))?
        > 0;
    let version = user_version(&conn)?;
    if has_data && version < MIGRATIONS.len() as i64 {
        backup_database(&conn, path, &format!("v{version}"))?;
    }
    conn.execute_batch(BASELINE)?;
    run_migrations(&mut conn, MIGRATIONS)?;
    Ok(conn)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Item {
    pub id: i64,
    pub content: String,
    pub note: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub tags: String,
    pub source_app: String,
    pub source_title: String,
    pub source_url: String,
    pub origin: String,
    pub prompt: String,
    pub favorite: bool,
    pub ai_status: String,
    pub ai_error: String,
    pub ai_fields: String,
    pub created_at: String,
    pub updated_at: String,
    /// None means the Inbox.
    pub project_id: Option<i64>,
    /// PNG files of an image item, in display order. Filled by a second query, not by `item_from_row`.
    #[serde(default)]
    pub images: Vec<ItemImage>,
}

/// One stored image of an item. `file_name` is a bare generated name, never a path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ItemImage {
    pub id: i64,
    pub file_name: String,
    pub width: i64,
    pub height: i64,
    pub position: i64,
}

const ITEM_COLS: &str = "id, content, note, kind, title, summary, tags, source_app, source_title, \
     source_url, origin, prompt, favorite, ai_status, ai_error, ai_fields, created_at, updated_at, project_id";
/// Index of the first column after ITEM_COLS in a query that selects extra columns.
const AFTER_ITEM_COLS: usize = 19;

fn item_from_row(r: &Row) -> rusqlite::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        content: r.get(1)?,
        note: r.get(2)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        summary: r.get(5)?,
        tags: r.get(6)?,
        source_app: r.get(7)?,
        source_title: r.get(8)?,
        source_url: r.get(9)?,
        origin: r.get(10)?,
        prompt: r.get(11)?,
        favorite: r.get::<_, i64>(12)? != 0,
        ai_status: r.get(13)?,
        ai_error: r.get(14)?,
        ai_fields: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
        project_id: r.get(18)?,
        images: Vec::new(),
    })
}

/// Loads the images of one item, ordered by position.
fn images_for(conn: &Connection, item_id: i64) -> rusqlite::Result<Vec<ItemImage>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, file_name, width, height, position FROM item_images
         WHERE item_id = ?1 ORDER BY position, id",
    )?;
    let rows = stmt
        .query_map([item_id], |r| {
            Ok(ItemImage { id: r.get(0)?, file_name: r.get(1)?, width: r.get(2)?, height: r.get(3)?, position: r.get(4)? })
        })?
        .collect();
    rows
}

fn attach_images(conn: &Connection, items: &mut [Item]) -> rusqlite::Result<()> {
    for it in items {
        it.images = images_for(conn, it.id)?;
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewCapture {
    pub content: String,
    pub note: String,
    pub kind: String,
    pub source_app: String,
    pub source_title: String,
    pub source_url: String,
    #[serde(default)]
    pub project_id: Option<i64>,
    #[serde(default)]
    pub title: String,
}

pub fn insert_capture(conn: &Connection, c: &NewCapture, ai_status: &str) -> rusqlite::Result<i64> {
    let ts = now();
    let kind = if c.kind.trim().is_empty() { "Auto" } else { c.kind.trim() };
    conn.execute(
        "INSERT INTO items (content, note, kind, source_app, source_title, source_url, origin, ai_status,
                            created_at, updated_at, project_id, content_index, title)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'capture', ?7, ?8, ?8, ?9, ?10, ?11)",
        params![
            c.content, c.note, kind, c.source_app, c.source_title, c.source_url, ai_status, ts, c.project_id,
            crate::markdown::strip_image_refs(&c.content), c.title
        ],
    )?;
    let id = conn.last_insert_rowid();
    set_content_hash(conn, id, &c.content)?;
    Ok(id)
}

/// Saves a capture unless the same text is already saved. Returns (item id, was_duplicate).
/// For a duplicate nothing new is created; a note typed with the new copy is kept by adding it
/// to the existing item's note, so it is not lost.
pub fn insert_or_find_capture(conn: &Connection, c: &NewCapture, ai_status: &str) -> rusqlite::Result<(i64, bool)> {
    let Some(id) = find_duplicate_in(conn, &c.content, c.project_id)? else {
        return Ok((insert_capture(conn, c, ai_status)?, false));
    };
    merge_note_into_item(conn, id, &c.note)?;
    Ok((id, true))
}

/// Adds `note` to the item's note unless it is blank or already contained in it.
pub fn merge_note_into_item(conn: &Connection, id: i64, note: &str) -> rusqlite::Result<()> {
    let new_note = note.trim();
    if !new_note.is_empty() {
        if let Some(existing) = get_item(conn, id)? {
            let old = existing.note.trim();
            if !old.contains(new_note) {
                let merged = if old.is_empty() { new_note.to_string() } else { format!("{old}\n{new_note}") };
                update_item(conn, id, &ItemPatch { note: Some(merged), ..Default::default() })?;
            }
        }
    }
    Ok(())
}

/// Records a stored PNG for an item. The name must be a generated bare file name.
pub fn insert_item_image(
    conn: &Connection,
    item_id: i64,
    file_name: &str,
    pixel_hash: &str,
    width: i64,
    height: i64,
    position: i64,
) -> rusqlite::Result<i64> {
    if !crate::images::is_valid_file_name(file_name) {
        return Err(rusqlite::Error::InvalidParameterName("file_name".into()));
    }
    conn.execute(
        "INSERT INTO item_images (item_id, file_name, pixel_hash, width, height, position, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![item_id, file_name, pixel_hash, width, height, position, now()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Id of the item that already holds an image with this pixel hash. Joined to `items`, so a
/// row without an item is never returned.
#[cfg(test)]
pub fn find_image_duplicate(conn: &Connection, pixel_hash: &str) -> rusqlite::Result<Option<i64>> {
    find_image_duplicate_in(conn,pixel_hash,None)
}

pub fn find_image_duplicate_in(conn: &Connection, pixel_hash: &str, project: Option<i64>) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT i.id FROM item_images m JOIN items i ON i.id = m.item_id
         WHERE m.pixel_hash = ?1 AND i.project_id IS ?2 ORDER BY i.id LIMIT 1",
        params![pixel_hash, project],
        |r| r.get(0),
    )
    .optional()
}

/// Every image file name the database refers to.
#[cfg_attr(not(test), allow(dead_code))] // used by tests and maintenance checks
pub fn all_image_file_names(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT file_name FROM item_images")?;
    let rows = stmt.query_map([], |r| r.get(0))?.collect();
    rows
}
pub struct ImportedMessage {
    pub external_id: String,
    pub origin: &'static str,
    pub content: String,
    pub prompt: String,
    pub title: String,
    pub source_app: String,
    pub source_url: String,
    pub created_at: String,
}

/// Inserts imported messages, skipping ones already imported. Returns how many were new.
pub fn insert_imported(conn: &mut Connection, msgs: &[ImportedMessage]) -> rusqlite::Result<usize> {
    let tx = conn.transaction()?;
    let mut added = 0;
    {
        let mut stmt = tx.prepare(
            "INSERT OR IGNORE INTO items (content, prompt, kind, title, source_app, source_title, source_url,
                                          origin, external_id, ai_status, created_at, updated_at, content_index)
             VALUES (?1, ?2, 'Imported', ?3, ?4, ?3, ?5, ?6, ?7, 'none', ?8, ?8, ?9)",
        )?;
        for m in msgs {
            added += stmt.execute(params![
                m.content, m.prompt, m.title, m.source_app, m.source_url, m.origin, m.external_id, m.created_at,
                crate::markdown::strip_image_refs(&m.content)
            ])?;
        }
    }
    tx.commit()?;
    Ok(added)
}

pub fn get_item(conn: &Connection, id: i64) -> rusqlite::Result<Option<Item>> {
    let item = conn
        .query_row(&format!("SELECT {ITEM_COLS} FROM items WHERE id = ?1"), [id], item_from_row)
        .optional()?;
    Ok(match item {
        Some(mut it) => {
            it.images = images_for(conn, it.id)?;
            Some(it)
        }
        None => None,
    })
}

pub fn get_items(conn: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<Item>> {
    let mut out = Vec::new();
    for id in ids {
        if let Some(it) = get_item(conn, *id)? {
            out.push(it);
        }
    }
    Ok(out)
}

/// `view` is one of: captured, all, favorites, imported, inbox, or `project:<id>`.
pub fn list_items(conn: &Connection, view: &str, limit: i64, offset: i64) -> rusqlite::Result<Vec<Item>> {
    let (filter, arg): (&str, Option<i64>) = match view {
        "all" => ("1=1", None),
        "favorites" => ("favorite = 1", None),
        "imported" => ("origin != 'capture'", None),
        "inbox" => ("origin = 'capture' AND project_id IS NULL", None),
        v => match v.strip_prefix("project:").and_then(|id| id.parse().ok()) {
            Some(id) => ("project_id = ?3", Some(id)),
            None => ("origin = 'capture'", None),
        },
    };
    let sql = format!(
        "SELECT {ITEM_COLS} FROM items WHERE {filter} ORDER BY created_at DESC, id DESC LIMIT ?1 OFFSET ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows: rusqlite::Result<Vec<Item>> = match arg {
        Some(id) => stmt.query_map(params![limit, offset, id], item_from_row)?.collect(),
        None => stmt.query_map(params![limit, offset], item_from_row)?.collect(),
    };
    let mut items = rows?;
    attach_images(conn, &mut items)?;
    Ok(items)
}

#[derive(Debug, Serialize)]
pub struct Counts {
    pub captured: i64,
    pub imported: i64,
    pub ai_pending: i64,
    pub inbox: i64,
}

pub fn counts(conn: &Connection) -> rusqlite::Result<Counts> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(origin = 'capture'), 0),
            COALESCE(SUM(origin != 'capture'), 0),
            COALESCE(SUM(ai_status = 'pending'), 0),
            COALESCE(SUM(origin = 'capture' AND project_id IS NULL), 0)
         FROM items",
        [],
        |r| Ok(Counts { captured: r.get(0)?, imported: r.get(1)?, ai_pending: r.get(2)?, inbox: r.get(3)? }),
    )
}

#[derive(Debug, Default, Deserialize)]
pub struct ItemPatch {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub kind: Option<String>,
    pub tags: Option<String>,
    pub note: Option<String>,
    pub content: Option<String>,
    pub favorite: Option<bool>,
}

/// Applies a user edit. Any field the user edits stops being marked as AI-generated.
pub fn update_item(conn: &Connection, id: i64, p: &ItemPatch) -> rusqlite::Result<()> {
    update_item_by(conn, id, p, "app")
}

/// How many old versions of one item are kept; older ones are dropped.
const VERSIONS_KEPT: i64 = 20;

/// Like `update_item`, and records who made the edit ("app" or the name of an AI app). When the
/// edit changes the text, title, summary, tags or note, the old values are saved first.
pub fn update_item_by(conn: &Connection, id: i64, p: &ItemPatch, edited_by: &str) -> rusqlite::Result<()> {
    let Some(item) = get_item(conn, id)? else { return Ok(()) };
    let text_changed = p.content.as_ref().is_some_and(|v| *v != item.content)
        || p.title.as_ref().is_some_and(|v| *v != item.title)
        || p.summary.as_ref().is_some_and(|v| *v != item.summary)
        || p.tags.as_ref().is_some_and(|v| normalize_tags(v) != item.tags)
        || p.note.as_ref().is_some_and(|v| *v != item.note);
    if text_changed {
        conn.execute(
            "INSERT INTO item_versions (item_id, content, note, title, summary, tags, project_id, edited_at, edited_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id, item.content, item.note, item.title, item.summary, item.tags, item.project_id, now(), edited_by
            ],
        )?;
        conn.execute(
            "DELETE FROM item_versions WHERE item_id = ?1 AND id NOT IN
               (SELECT id FROM item_versions WHERE item_id = ?1 ORDER BY id DESC LIMIT ?2)",
            params![id, VERSIONS_KEPT],
        )?;
    }
    let mut ai_fields: Vec<String> =
        item.ai_fields.split(',').filter(|s| !s.is_empty()).map(String::from).collect();
    let mut touch = |name: &str, changed: bool| {
        if changed {
            ai_fields.retain(|f| f != name);
        }
    };
    touch("title", p.title.as_ref().is_some_and(|v| *v != item.title));
    touch("summary", p.summary.as_ref().is_some_and(|v| *v != item.summary));
    touch("kind", p.kind.as_ref().is_some_and(|v| *v != item.kind));
    touch("tags", p.tags.as_ref().is_some_and(|v| *v != item.tags));
    let is_capture = item.origin == "capture";
    let final_content = p.content.clone().unwrap_or(item.content);
    let content_index = crate::markdown::strip_image_refs(&final_content);
    conn.execute(
        "UPDATE items SET
            title = ?2, summary = ?3, kind = ?4, tags = ?5, note = ?6, content = ?7,
            favorite = ?8, ai_fields = ?9, updated_at = ?10, content_index = ?11
         WHERE id = ?1",
        params![
            id,
            p.title.clone().unwrap_or(item.title),
            p.summary.clone().unwrap_or(item.summary),
            p.kind.clone().unwrap_or(item.kind),
            p.tags.clone().map(|t| normalize_tags(&t)).unwrap_or(item.tags),
            p.note.clone().unwrap_or(item.note),
            final_content,
            p.favorite.unwrap_or(item.favorite) as i64,
            ai_fields.join(","),
            now(),
            content_index,
        ],
    )?;
    if let (Some(text), true) = (&p.content, is_capture) {
        set_content_hash(conn, id, text)?; // keep duplicate detection in step with edits
    }
    Ok(())
}

/// Sets the tags of an item without touching anything else (no edit-history row, no change to
/// the AI-field marks): for tags given when the item is first saved.
pub fn set_tags(conn: &Connection, id: i64, tags: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE items SET tags = ?2 WHERE id = ?1", params![id, normalize_tags(tags)])?;
    Ok(())
}

pub fn normalize_tags(raw: &str) -> String {
    let mut seen = Vec::<String>::new();
    for t in raw.split(',') {
        let t = t.trim().to_lowercase();
        if !t.is_empty() && !seen.contains(&t) {
            seen.push(t);
        }
    }
    seen.join(", ")
}

pub fn delete_item(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM items WHERE id = ?1", [id])?;
    Ok(())
}

/// Deletes the item (its image rows go with it) and returns the image file names that no other
/// item references, so the caller can remove those files.
pub fn delete_item_with_files(conn: &Connection, id: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT file_name FROM item_images m
         WHERE m.item_id = ?1
           AND NOT EXISTS (SELECT 1 FROM item_images o WHERE o.file_name = m.file_name AND o.item_id != ?1)",
    )?;
    let names: Vec<String> = stmt.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?;
    drop(stmt);
    delete_item(conn, id)?;
    Ok(names)
}

// ---------- Projects ----------

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub color: String,
    /// Number of items in the project.
    pub count: i64,
}

/// Distinct, readable on white and on dark backgrounds; picked in turn for new projects.
const PROJECT_COLORS: [&str; 8] =
    ["#2f6fec", "#0f9d76", "#d9534f", "#8e5bd8", "#e08a00", "#1a9bb5", "#c2448f", "#5f7d1f"];

pub fn list_projects(conn: &Connection) -> rusqlite::Result<Vec<Project>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.name, p.color, COUNT(i.id)
         FROM projects p LEFT JOIN items i ON i.project_id = p.id
         GROUP BY p.id ORDER BY p.name COLLATE NOCASE",
    )?;
    let rows = stmt
        .query_map([], |r| Ok(Project { id: r.get(0)?, name: r.get(1)?, color: r.get(2)?, count: r.get(3)? }))?
        .collect();
    rows
}

pub fn project_exists(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    conn.prepare("SELECT 1 FROM projects WHERE id = ?1")?.exists([id])
}

pub fn get_project(conn: &Connection, id: i64) -> rusqlite::Result<Option<Project>> {
    Ok(list_projects(conn)?.into_iter().find(|p| p.id == id))
}

fn clean_project_name(name: &str) -> Result<String, String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("Give the project a name".into());
    }
    if name.chars().count() > 60 {
        return Err("Keep the project name under 60 characters".into());
    }
    if name.eq_ignore_ascii_case("inbox") {
        return Err("\"Inbox\" is already there for unsorted items".into());
    }
    Ok(name)
}

fn name_taken(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation)
}

pub fn create_project(conn: &Connection, name: &str) -> Result<Project, String> {
    let name = clean_project_name(name)?;
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let color = PROJECT_COLORS[(n as usize) % PROJECT_COLORS.len()];
    conn.execute(
        "INSERT INTO projects (name, color, created_at) VALUES (?1, ?2, ?3)",
        params![name, color, now()],
    )
    .map_err(|e| if name_taken(&e) { format!("There's already a project called {name}") } else { e.to_string() })?;
    Ok(Project { id: conn.last_insert_rowid(), name, color: color.into(), count: 0 })
}

pub fn rename_project(conn: &Connection, id: i64, name: &str) -> Result<(), String> {
    let name = clean_project_name(name)?;
    conn.execute("UPDATE projects SET name = ?2 WHERE id = ?1", params![id, name])
        .map_err(|e| if name_taken(&e) { format!("There's already a project called {name}") } else { e.to_string() })?;
    Ok(())
}

/// Deletes the project; its items move to the Inbox rather than being deleted.
pub fn delete_project(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE items SET project_id = NULL WHERE project_id = ?1", [id])?;
    conn.execute("DELETE FROM projects WHERE id = ?1", [id])?;
    Ok(())
}

/// Moves an item to a project, or to the Inbox with None.
pub fn set_item_project(conn: &Connection, item_id: i64, project_id: Option<i64>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE items SET project_id = ?2, updated_at = ?3 WHERE id = ?1",
        params![item_id, project_id, now()],
    )?;
    Ok(())
}

// ---------- AI enrichment queue ----------

pub fn next_pending_ai(conn: &Connection) -> rusqlite::Result<Option<Item>> {
    conn.query_row(
        &format!("SELECT {ITEM_COLS} FROM items WHERE ai_status = 'pending' ORDER BY id LIMIT 1"),
        [],
        item_from_row,
    )
    .optional()
}

pub fn set_ai_status(conn: &Connection, id: i64, status: &str, error: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE items SET ai_status = ?2, ai_error = ?3 WHERE id = ?1",
        params![id, status, error],
    )?;
    Ok(())
}

/// Fills only fields the user has not set; records which fields came from AI.
pub fn apply_ai(
    conn: &Connection,
    id: i64,
    title: &str,
    summary: &str,
    kind: &str,
    tags: &[String],
) -> rusqlite::Result<()> {
    let Some(item) = get_item(conn, id)? else { return Ok(()) };
    let mut fields = Vec::new();
    let new_title = if item.title.is_empty() { fields.push("title"); title.to_string() } else { item.title };
    let new_summary =
        if item.summary.is_empty() { fields.push("summary"); summary.to_string() } else { item.summary };
    let new_kind = if item.kind == "Auto" { fields.push("kind"); kind.to_string() } else { item.kind };
    let new_tags = if item.tags.is_empty() {
        fields.push("tags");
        normalize_tags(&tags.join(","))
    } else {
        item.tags
    };
    conn.execute(
        "UPDATE items SET title = ?2, summary = ?3, kind = ?4, tags = ?5, ai_fields = ?6,
                          ai_status = 'done', ai_error = '', updated_at = ?7
         WHERE id = ?1",
        params![id, new_title, new_summary, new_kind, new_tags, fields.join(","), now()],
    )?;
    Ok(())
}

pub fn requeue_ai(conn: &Connection, id: Option<i64>) -> rusqlite::Result<usize> {
    match id {
        Some(id) => conn.execute(
            "UPDATE items SET ai_status = 'pending', ai_error = '' WHERE id = ?1 AND origin = 'capture'",
            [id],
        ),
        None => conn.execute(
            "UPDATE items SET ai_status = 'pending', ai_error = '' WHERE origin = 'capture' AND ai_status IN ('error', 'off')",
            [],
        ),
    }
}

// ---------- Search ----------

#[derive(Debug, Serialize)]
pub struct SearchHit {
    pub item: Item,
    /// Excerpt with matches wrapped in \u{2} ... \u{3}.
    pub snippet: String,
}

/// Turns free text into a safe FTS5 query: every word must match, the last one as a prefix.
fn fts_query(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-' || c == '.'))
        .map(|w| w.trim_matches(|c: char| c == '-' || c == '.'))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect();
    if words.is_empty() {
        return None;
    }
    let mut s = words.join(" ");
    s.push('*');
    Some(s)
}

/// Words that carry no meaning in a question, so they are left out of an any-word search.
const STOPWORDS: &[&str] = &[
    "a", "about", "an", "and", "any", "are", "as", "at", "be", "been", "but", "by", "can", "did", "do", "does",
    "for", "from", "had", "has", "have", "how", "i", "in", "is", "it", "its", "me", "my", "of", "on", "or", "our",
    "say", "said", "she", "so", "that", "the", "their", "them", "then", "there", "these", "they", "this", "to",
    "was", "we", "were", "what", "when", "where", "which", "who", "why", "will", "with", "would", "you", "your",
    "am", "could", "should", "shall", "might", "may", "must", "if", "into", "than", "just", "also", "not", "no",
    "some", "get", "got", "need", "want", "tell", "show", "give", "find", "know", "think", "up", "out",
];

/// Turns a question into an FTS5 query where any word may match: stopwords are dropped and the
/// rest are OR'd, so bm25 ranks notes that match more of them (and rarer ones) higher. If the
/// question is only stopwords, they are all kept.
pub fn fts_query_any(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-' || c == '.'))
        .map(|w| w.trim_matches(|c: char| c == '-' || c == '.'))
        .filter(|w| !w.is_empty())
        .map(|w| w.replace('"', ""))
        .collect();
    let mut keep: Vec<&String> = words.iter().filter(|w| !STOPWORDS.contains(&w.to_lowercase().as_str())).collect();
    if keep.is_empty() {
        keep = words.iter().collect();
    }
    keep.dedup();
    if keep.is_empty() {
        return None;
    }
    Some(keep.iter().map(|w| format!("\"{w}\"")).collect::<Vec<_>>().join(" OR "))
}

/// How the words of a query must match.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MatchMode {
    /// Every word must match, the last as a prefix: type-ahead in the search popup.
    All,
    /// Any word may match: a question typed or asked by an AI app.
    Any,
}

/// Narrows a search to part of the library.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scope {
    Everything,
    Inbox,
    Project(i64),
}

impl Scope {
    /// From the frontend: None = everything, 0 = Inbox, otherwise a project id.
    pub fn from_arg(project: Option<i64>) -> Self {
        match project {
            None => Scope::Everything,
            Some(0) => Scope::Inbox,
            Some(id) => Scope::Project(id),
        }
    }
}

pub fn search(
    conn: &Connection,
    q: &str,
    include_imported: bool,
    scope: Scope,
    limit: i64,
) -> rusqlite::Result<Vec<SearchHit>> {
    search_with(conn, q, include_imported, scope, limit, MatchMode::All)
}

pub fn search_with(
    conn: &Connection,
    q: &str,
    include_imported: bool,
    scope: Scope,
    limit: i64,
    mode: MatchMode,
) -> rusqlite::Result<Vec<SearchHit>> {
    let fq = match mode {
        MatchMode::All => fts_query(q),
        MatchMode::Any => fts_query_any(q),
    };
    let Some(fq) = fq else {
        let view = match scope {
            Scope::Inbox => "inbox".to_string(),
            Scope::Project(id) => format!("project:{id}"),
            Scope::Everything if include_imported => "all".to_string(),
            Scope::Everything => "captured".to_string(),
        };
        return Ok(list_items(conn, &view, limit, 0)?
            .into_iter()
            .map(|item| {
                let snippet = item.content.chars().take(220).collect();
                SearchHit { item, snippet }
            })
            .collect());
    };
    let origin_filter = if include_imported { "" } else { "AND i.origin = 'capture'" };
    let scope_filter = match scope {
        Scope::Everything => String::new(),
        Scope::Inbox => "AND i.origin = 'capture' AND i.project_id IS NULL".to_string(),
        Scope::Project(_) => "AND i.project_id = ?3".to_string(),
    };
    // bm25 is lower-is-better (negative); scaling captured items by 1.5 ranks them above imports.
    let sql = format!(
        "SELECT {cols}, snippet(items_fts, 2, char(2), char(3), '…', 24)
         FROM items_fts JOIN items i ON i.id = items_fts.rowid
         WHERE items_fts MATCH ?1 {origin_filter} {scope_filter}
         ORDER BY bm25(items_fts, 6.0, 3.0, 1.0, 2.0, 3.0, 1.0, 2.0)
                  * CASE WHEN i.origin = 'capture' THEN 1.5 ELSE 1.0 END
         LIMIT ?2",
        cols = ITEM_COLS.split(", ").map(|c| format!("i.{c}")).collect::<Vec<_>>().join(", ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let map_hit = |r: &Row| Ok(SearchHit { item: item_from_row(r)?, snippet: r.get(AFTER_ITEM_COLS)? });
    let hits: rusqlite::Result<Vec<SearchHit>> = match scope {
        Scope::Project(id) => stmt.query_map(params![fq, limit, id], map_hit)?.collect(),
        _ => stmt.query_map(params![fq, limit], map_hit)?.collect(),
    };
    let mut hits = hits?;
    for h in &mut hits {
        h.item.images = images_for(conn, h.item.id)?;
    }
    Ok(hits)
}

// ---------- Usage log ----------

pub fn log_event(conn: &Connection, kind: &str, item_id: Option<i64>, detail: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO events (ts, kind, item_id, detail) VALUES (?1, ?2, ?3, ?4)",
        params![now(), kind, item_id, detail],
    )?;
    Ok(())
}

/// Removes the capture event of an item that was saved by mistake and undone.
pub fn delete_capture_event(conn: &Connection, item_id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM events WHERE kind = 'capture' AND item_id = ?1", [item_id])?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct WeekStats {
    pub week_start: String,
    pub captures: i64,
    pub searches: i64,
    pub retrievals: i64,
    pub context_packs: i64,
    pub misses: i64,
    /// Searches and full reads done by AI apps through the MCP server.
    pub ai_reads: i64,
    /// Memories AI apps saved through the MCP server.
    pub ai_saves: i64,
}

/// Per-week (Monday start) counts of the trial metrics, newest week first.
pub fn weekly_stats(conn: &Connection) -> rusqlite::Result<Vec<WeekStats>> {
    let mut stmt = conn.prepare(
        "SELECT date(substr(ts, 1, 10), 'weekday 0', '-6 days') AS wk,
                SUM(kind = 'capture'), SUM(kind = 'search'), SUM(kind = 'retrieval'),
                SUM(kind = 'context_pack'), SUM(kind = 'miss'),
                SUM((kind = 'search' AND detail = 'mcp') OR (kind = 'retrieval' AND detail = 'mcp:get')),
                SUM(kind = 'capture' AND detail LIKE 'mcp: %')
         FROM events GROUP BY wk ORDER BY wk DESC LIMIT 26",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(WeekStats {
                week_start: r.get(0)?,
                captures: r.get(1)?,
                searches: r.get(2)?,
                retrievals: r.get(3)?,
                context_packs: r.get(4)?,
                misses: r.get(5)?,
                ai_reads: r.get(6)?,
                ai_saves: r.get(7)?,
            })
        })?
        .collect();
    rows
}

#[derive(Debug, Serialize)]
pub struct EventRow {
    pub ts: String,
    pub kind: String,
    pub item_id: Option<i64>,
    pub detail: String,
}

pub fn recent_misses(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<EventRow>> {
    let mut stmt = conn.prepare(
        "SELECT ts, kind, item_id, detail FROM events WHERE kind = 'miss' ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = stmt
        .query_map([limit], |r| {
            Ok(EventRow { ts: r.get(0)?, kind: r.get(1)?, item_id: r.get(2)?, detail: r.get(3)? })
        })?
        .collect();
    rows
}

pub fn all_captured(conn: &Connection) -> rusqlite::Result<Vec<Item>> {
    list_items(conn, "captured", i64::MAX, 0)
}

#[cfg(test)]
mod rich_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let dir = std::env::temp_dir().join(format!("recallos-test-{}-{}.db", std::process::id(), rand_suffix()));
        open(&dir).unwrap()
    }
    fn rand_suffix() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    }

    #[test]
    fn capture_search_edit_roundtrip() {
        let conn = mem();
        let id = insert_capture(
            &conn,
            &NewCapture {
                content: "We chose Tauri over Electron because of memory use".into(),
                note: "desktop shell".into(),
                kind: "Decision".into(),
                source_app: "chrome.exe".into(),
                source_title: "ChatGPT".into(),
                source_url: String::new(),
                project_id: None,
                title: String::new(),
            },
            "pending",
        )
        .unwrap();
        let hits = search(&conn, "taur", false, Scope::Everything, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].snippet.contains('\u{2}'));

        apply_ai(&conn, id, "Tauri vs Electron", "Picked Tauri.", "Idea", &["Desktop".into(), "tauri".into()])
            .unwrap();
        let it = get_item(&conn, id).unwrap().unwrap();
        assert_eq!(it.kind, "Decision", "user-chosen kind must not be overwritten by AI");
        assert_eq!(it.tags, "desktop, tauri");
        assert_eq!(it.ai_fields, "title,summary,tags");

        update_item(&conn, id, &ItemPatch { title: Some("My title".into()), ..Default::default() }).unwrap();
        let it = get_item(&conn, id).unwrap().unwrap();
        assert_eq!(it.ai_fields, "summary,tags");
        assert_eq!(search(&conn, "my title", false, Scope::Everything, 10).unwrap().len(), 1);

        delete_item(&conn, id).unwrap();
        assert!(search(&conn, "tauri", true, Scope::Everything, 10).unwrap().is_empty());
    }

    #[test]
    fn hostile_queries_do_not_error() {
        let conn = mem();
        for q in ["\"", "AND OR NOT", "a*b", "(", "c++ -x", "   ", "NEAR(", "col:val"] {
            search(&conn, q, true, Scope::Everything, 5).unwrap();
        }
    }

    #[test]
    fn projects_scope_search_and_survive_deletion() {
        let conn = mem();
        let p = create_project(&conn, "  SampleCo  ").unwrap();
        assert_eq!(p.name, "SampleCo");
        assert!(create_project(&conn, "sampleco").is_err(), "names are unique, ignoring case");
        assert!(create_project(&conn, "Inbox").is_err());
        let cap = |text: &str, project_id| NewCapture { content: text.into(), project_id, ..Default::default() };
        let a = insert_capture(&conn, &cap("pricing tiers for metric", Some(p.id)), "off").unwrap();
        let b = insert_capture(&conn, &cap("pricing page copy", None), "off").unwrap();

        let in_project = search(&conn, "pricing", false, Scope::Project(p.id), 10).unwrap();
        assert_eq!(in_project.iter().map(|h| h.item.id).collect::<Vec<_>>(), vec![a]);
        let in_inbox = search(&conn, "", false, Scope::Inbox, 10).unwrap();
        assert_eq!(in_inbox.iter().map(|h| h.item.id).collect::<Vec<_>>(), vec![b]);
        assert_eq!(counts(&conn).unwrap().inbox, 1);
        assert_eq!(list_projects(&conn).unwrap()[0].count, 1);

        set_item_project(&conn, b, Some(p.id)).unwrap();
        assert_eq!(list_items(&conn, &format!("project:{}", p.id), 10, 0).unwrap().len(), 2);

        delete_project(&conn, p.id).unwrap();
        assert_eq!(counts(&conn).unwrap().inbox, 2, "items of a deleted project go to the Inbox");
        assert!(get_item(&conn, a).unwrap().is_some());
    }

    #[test]
    fn stats_group_by_week() {
        let conn = mem();
        log_event(&conn, "capture", None, "").unwrap();
        log_event(&conn, "retrieval", Some(1), "copy").unwrap();
        log_event(&conn, "miss", None, "gpu pricing").unwrap();
        let s = weekly_stats(&conn).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].captures, s[0].retrievals, s[0].misses), (1, 1, 1));
        assert_eq!((s[0].ai_reads, s[0].ai_saves), (0, 0));
        assert_eq!(recent_misses(&conn, 5).unwrap()[0].detail, "gpu pricing");
    }

    #[test]
    fn stats_count_what_ai_apps_did_separately_but_inside_the_trial_numbers() {
        let conn = mem();
        log_event(&conn, "search", None, "mcp").unwrap();
        log_event(&conn, "retrieval", Some(1), "mcp:get").unwrap();
        log_event(&conn, "capture", Some(2), "mcp: Claude Code (MCP)").unwrap();
        // The user's own searches and copies, even one that starts with the same letters.
        log_event(&conn, "search", None, "mcp server notes").unwrap();
        log_event(&conn, "retrieval", Some(1), "copy").unwrap();
        log_event(&conn, "capture", Some(3), "bubble: Chrome").unwrap();
        let s = weekly_stats(&conn).unwrap();
        assert_eq!((s[0].ai_reads, s[0].ai_saves), (2, 1));
        assert_eq!((s[0].searches, s[0].retrievals, s[0].captures), (2, 2, 2), "AI app use counts toward the trial numbers too");
    }

    // ---- migrations ----

    fn temp_db(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("recallos-mig-{name}-{}-{}", std::process::id(), rand_suffix()));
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

    #[test]
    fn fresh_database_gets_the_latest_version_and_no_backup() {
        let p = temp_db("fresh");
        let conn = open(&p).unwrap();
        assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        assert!(backups_in(&p).is_empty());
        drop(conn);
        // Reopening is a no-op: still no backup.
        let conn = open(&p).unwrap();
        assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        assert!(backups_in(&p).is_empty());
    }

    #[test]
    fn old_database_without_project_column_is_upgraded_with_a_backup() {
        let p = temp_db("old");
        {
            // The first release: no projects table, no project_id, user_version 0.
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, content TEXT NOT NULL, note TEXT NOT NULL DEFAULT '',
                    kind TEXT NOT NULL DEFAULT 'Auto', title TEXT NOT NULL DEFAULT '', summary TEXT NOT NULL DEFAULT '',
                    tags TEXT NOT NULL DEFAULT '', source_app TEXT NOT NULL DEFAULT '', source_title TEXT NOT NULL DEFAULT '',
                    source_url TEXT NOT NULL DEFAULT '', origin TEXT NOT NULL DEFAULT 'capture', external_id TEXT UNIQUE,
                    prompt TEXT NOT NULL DEFAULT '', favorite INTEGER NOT NULL DEFAULT 0, ai_status TEXT NOT NULL DEFAULT 'none',
                    ai_error TEXT NOT NULL DEFAULT '', ai_fields TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL);
                 INSERT INTO items (content, created_at, updated_at) VALUES ('keep me', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');",
            )
            .unwrap();
        }
        let conn = open(&p).unwrap();
        assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        let it = get_item(&conn, 1).unwrap().unwrap();
        assert_eq!((it.content.as_str(), it.project_id), ("keep me", None));
        let baks = backups_in(&p);
        assert_eq!(baks.len(), 1);
        // The backup is the pre-upgrade file: it opens and has no project column.
        let b = Connection::open(&baks[0]).unwrap();
        let n: i64 = b.query_row("SELECT count(*) FROM pragma_table_info('items') WHERE name='project_id'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        let kept: String = b.query_row("SELECT content FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, "keep me");
    }

    #[test]
    fn version_2_database_upgrades_with_content_unchanged_and_image_refs_unsearchable() {
        let p = temp_db("v2to3");
        let contents = ["", "héllo wörld 日本語 zebra", "see ![x](recall-image:0123456789abcdef0123456789abcdef.png) giraffe"];
        {
            let mut conn = Connection::open(&p).unwrap();
            conn.execute_batch(BASELINE).unwrap();
            run_migrations(&mut conn, &MIGRATIONS[..2]).unwrap();
            for c in contents {
                conn.execute(
                    "INSERT INTO items (content, created_at, updated_at) VALUES (?1, 't', 't')",
                    [c],
                )
                .unwrap();
            }
            assert_eq!(user_version(&conn).unwrap(), 2);
        }
        let conn = open(&p).unwrap();
        assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(backups_in(&p).len(), 1);
        for (i, c) in contents.iter().enumerate() {
            let (got, upd): (String, String) = conn
                .query_row("SELECT content, updated_at FROM items WHERE id = ?1", [i as i64 + 1], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!((got.as_str(), upd.as_str()), (*c, "t"));
        }
        assert!(!search(&conn, "zebra", true, Scope::Everything, 10).unwrap().is_empty());
        assert!(!search(&conn, "giraffe", true, Scope::Everything, 10).unwrap().is_empty());
        assert!(search(&conn, "01234567", true, Scope::Everything, 10).unwrap().is_empty());
        let n: i64 = conn.query_row("SELECT count(*) FROM item_images", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn failed_migration_rolls_back_and_keeps_the_old_version() {
        let p = temp_db("fail");
        let mut conn = open(&p).unwrap();
        let base = user_version(&conn).unwrap();
        let good: Migration = |tx| tx.execute_batch("CREATE TABLE extra_a (x INTEGER);");
        let bad: Migration = |tx| {
            tx.execute_batch("CREATE TABLE extra_b (x INTEGER);")?;
            tx.execute_batch("THIS IS NOT SQL;")
        };
        let mut list: Vec<Migration> = MIGRATIONS.to_vec();
        list.push(good);
        list.push(bad);
        let err = run_migrations(&mut conn, &list).unwrap_err();
        assert!(err.0.contains("failed"), "{}", err.0);
        assert_eq!(user_version(&conn).unwrap(), base + 1, "the good one stays applied");
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE name LIKE 'extra_%'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(tables, vec!["extra_a".to_string()], "the half-applied one rolled back");
    }

    #[test]
    fn duplicates_never_merge_across_project_boundaries() {
        let db = open(Path::new(":memory:")).unwrap();
        let project = create_project(&db,"Shared").unwrap().id;
        let mut c = NewCapture { content:"same content".into(),project_id:Some(project),..Default::default() };
        let (shared,_) = insert_or_find_capture(&db,&c,"off").unwrap();
        c.project_id=None;
        c.note="private note".into();
        let (inbox,duplicate)=insert_or_find_capture(&db,&c,"off").unwrap();
        assert!(!duplicate);
        assert_ne!(inbox,shared);
        assert!(get_item(&db,shared).unwrap().unwrap().note.is_empty());
        assert_eq!(insert_or_find_capture(&db,&c,"off").unwrap(),(inbox,true));
        insert_item_image(&db,shared,"0123456789abcdef0123456789abcdef.png","test",2,2,0).unwrap();
        assert_eq!(find_image_duplicate_in(&db,"test",None).unwrap(),None);
        assert_eq!(find_image_duplicate_in(&db,"test",Some(project)).unwrap(),Some(shared));
    }

    #[test]
    fn only_the_newest_backups_are_kept() {
        let p = temp_db("prune");
        let conn = open(&p).unwrap();
        for i in 0..5 {
            backup_database(&conn, &p, &format!("v{i}")).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1100)); // distinct names and times
        }
        assert_eq!(backups_in(&p).len(), BACKUPS_KEPT);
    }

    #[test]
    fn a_damaged_file_is_refused_and_left_untouched() {
        let p = temp_db("damaged");
        std::fs::write(&p, b"this is not a sqlite database at all, just some text padding").unwrap();
        let before = std::fs::read(&p).unwrap();
        let err = open(&p).unwrap_err();
        assert!(!err.0.is_empty());
        assert_eq!(std::fs::read(&p).unwrap(), before, "file must not be modified or recreated");
    }

    #[test]
    fn project_search_binds_the_id() {
        let conn = mem();
        let p = create_project(&conn, "Bound").unwrap();
        insert_capture(&conn, &NewCapture { content: "needle in project".into(), project_id: Some(p.id), ..Default::default() }, "off").unwrap();
        insert_capture(&conn, &NewCapture { content: "needle in inbox".into(), ..Default::default() }, "off").unwrap();
        let hits = search(&conn, "needle", false, Scope::Project(p.id), 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.project_id, Some(p.id));
    }
    // ---- duplicates and delete ----

    fn cap(text: &str) -> NewCapture {
        NewCapture { content: text.into(), ..Default::default() }
    }

    #[test]
    fn same_text_is_found_even_with_different_whitespace() {
        let conn = mem();
        let id = insert_capture(&conn, &cap("Use  Tauri\nfor the tray app"), "off").unwrap();
        assert_eq!(find_duplicate(&conn, "Use Tauri for the tray app").unwrap(), Some(id));
        assert_eq!(find_duplicate(&conn, "  Use Tauri for the tray app \n").unwrap(), Some(id));
        assert_eq!(find_duplicate(&conn, "Use Tauri for the tray apps").unwrap(), None);
        assert_eq!(find_duplicate(&conn, "use tauri for the tray app").unwrap(), None, "case still matters");
    }

    #[test]
    fn imported_messages_are_not_treated_as_duplicates_of_captures() {
        let mut conn = mem();
        let m = ImportedMessage {
            external_id: "chatgpt:c:m".into(),
            origin: "chatgpt",
            content: "Same words".into(),
            prompt: String::new(),
            title: "T".into(),
            source_app: "ChatGPT".into(),
            source_url: String::new(),
            created_at: now(),
        };
        assert_eq!(insert_imported(&mut conn, &[m]).unwrap(), 1);
        assert_eq!(find_duplicate(&conn, "Same words").unwrap(), None);
    }

    #[test]
    fn migration_backfills_hashes_of_existing_captures() {
        let p = temp_db("backfill");
        {
            let conn = open(&p).unwrap();
            insert_capture(&conn, &cap("old text"), "off").unwrap();
            // Pretend this database was last opened before duplicate detection existed.
            conn.execute_batch("DROP TABLE capture_hashes; PRAGMA user_version = 1;").unwrap();
        }
        let conn = open(&p).unwrap();
        assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        assert!(find_duplicate(&conn, "old   text").unwrap().is_some());
    }

    #[test]
    fn delete_library_empties_everything_including_search() {
        let p = temp_db("wipe");
        let conn = open(&p).unwrap();
        let pr = create_project(&conn, "Gone").unwrap();
        insert_capture(&conn, &NewCapture { content: "secret zebra".into(), project_id: Some(pr.id), ..Default::default() }, "off").unwrap();
        log_event(&conn, "capture", Some(1), "x").unwrap();
        backup_database(&conn, &p, "before-delete").unwrap();
        delete_library(&conn).unwrap();
        for table in ["items", "projects", "events"] {
            let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "{table} should be empty");
        }
        assert!(search(&conn, "zebra", true, Scope::Everything, 10).unwrap().is_empty());
        let fts: i64 = conn.query_row("SELECT count(*) FROM items_fts WHERE items_fts MATCH 'zebra'", [], |r| r.get(0)).unwrap();
        assert_eq!(fts, 0);
        // The library still works afterwards, and the backup holds the old data.
        insert_capture(&conn, &cap("fresh start"), "off").unwrap();
        assert_eq!(search(&conn, "fresh", true, Scope::Everything, 10).unwrap().len(), 1);
        let bak = backups_in(&p).into_iter().find(|b| b.to_string_lossy().contains("before-delete")).unwrap();
        let b = Connection::open(bak).unwrap();
        let n: i64 = b.query_row("SELECT count(*) FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }
    #[test]
    fn editing_the_text_moves_duplicate_detection_with_it() {
        let conn = mem();
        let id = insert_capture(&conn, &cap("first wording"), "off").unwrap();
        update_item(&conn, id, &ItemPatch { content: Some("second wording".into()), ..Default::default() }).unwrap();
        assert_eq!(find_duplicate(&conn, "second wording").unwrap(), Some(id));
        assert_eq!(find_duplicate(&conn, "first wording").unwrap(), None);
        delete_item(&conn, id).unwrap();
        let n: i64 = conn.query_row("SELECT count(*) FROM capture_hashes", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "hash rows go with their item");
    }

    #[test]
    fn saving_the_same_text_twice_keeps_one_item_and_the_new_note() {
        let conn = mem();
        let (a, dup_a) = insert_or_find_capture(&conn, &cap("One   idea"), "off").unwrap();
        assert!(!dup_a);
        let with_note = NewCapture { content: "One idea\n".into(), note: "why it matters".into(), ..Default::default() };
        let (b, dup_b) = insert_or_find_capture(&conn, &with_note, "off").unwrap();
        assert_eq!((b, dup_b), (a, true));
        let (c, _) = insert_or_find_capture(&conn, &with_note, "off").unwrap();
        assert_eq!(c, a);
        let n: i64 = conn.query_row("SELECT count(*) FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        let it = get_item(&conn, a).unwrap().unwrap();
        assert_eq!(it.note, "why it matters", "same note is not added twice");
        let other = NewCapture { content: "One idea".into(), note: "second thought".into(), ..Default::default() };
        insert_or_find_capture(&conn, &other, "off").unwrap();
        assert_eq!(get_item(&conn, a).unwrap().unwrap().note, "why it matters\nsecond thought");
    }

    // ---- item images ----

    const IMG_A: &str = "0123456789abcdef0123456789abcdef.png";
    const IMG_B: &str = "fedcba9876543210fedcba9876543210.png";

    #[test]
    fn images_attach_in_position_order_and_names_are_validated() {
        let conn = mem();
        let id = insert_capture(&conn, &NewCapture { title: "Shot".into(), ..cap("![x](recall-image:a)") }, "off").unwrap();
        assert!(insert_item_image(&conn, id, "../evil.png", "h", 1, 1, 0).is_err());
        insert_item_image(&conn, id, IMG_B, "h2", 20, 10, 1).unwrap();
        insert_item_image(&conn, id, IMG_A, "h1", 30, 40, 0).unwrap();
        let it = get_item(&conn, id).unwrap().unwrap();
        assert_eq!(it.title, "Shot");
        let names: Vec<_> = it.images.iter().map(|i| i.file_name.as_str()).collect();
        assert_eq!(names, [IMG_A, IMG_B]);
        assert_eq!((it.images[0].width, it.images[0].height), (30, 40));
        assert_eq!(list_items(&conn, "captured", 10, 0).unwrap()[0].images.len(), 2);
        assert_eq!(get_items(&conn, &[id]).unwrap()[0].images.len(), 2);
        assert_eq!(all_captured(&conn).unwrap()[0].images.len(), 2);
        assert_eq!(all_image_file_names(&conn).unwrap().len(), 2);
    }

    #[test]
    fn image_duplicate_and_title_search() {
        let conn = mem();
        let id = insert_capture(&conn, &NewCapture { title: "Zebra chart".into(), ..cap("img") }, "off").unwrap();
        insert_item_image(&conn, id, IMG_A, "pix", 1, 1, 0).unwrap();
        assert_eq!(find_image_duplicate(&conn, "pix").unwrap(), Some(id));
        assert_eq!(find_image_duplicate(&conn, "other").unwrap(), None);
        let hits = search(&conn, "zebra", false, Scope::Everything, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.images.len(), 1);
        merge_note_into_item(&conn, id, "first").unwrap();
        merge_note_into_item(&conn, id, "first").unwrap();
        assert_eq!(get_item(&conn, id).unwrap().unwrap().note, "first");
    }

    #[test]
    fn delete_with_files_returns_only_unshared_names() {
        let conn = mem();
        let a = insert_capture(&conn, &cap("one"), "off").unwrap();
        let b = insert_capture(&conn, &cap("two"), "off").unwrap();
        insert_item_image(&conn, a, IMG_A, "h1", 1, 1, 0).unwrap();
        insert_item_image(&conn, a, IMG_B, "h2", 1, 1, 1).unwrap();
        insert_item_image(&conn, b, IMG_B, "h2", 1, 1, 0).unwrap();
        assert_eq!(delete_item_with_files(&conn, a).unwrap(), vec![IMG_A.to_string()]);
        assert!(get_item(&conn, a).unwrap().is_none());
        assert_eq!(find_image_duplicate(&conn, "h1").unwrap(), None);
        assert_eq!(delete_item_with_files(&conn, b).unwrap(), vec![IMG_B.to_string()]);
        assert!(all_image_file_names(&conn).unwrap().is_empty());
    }
}
