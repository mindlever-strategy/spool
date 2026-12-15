//! Where the vectors live (the `item_chunks` and `item_embeddings` tables) and how they are searched.
//! Only captured notes are embedded, never imported chat history: that can be many thousands of
//! messages, and it stays searchable by keyword.

use super::{chunk, rank};
use crate::db::{self, Scope};
use rusqlite::{params, Connection};
use std::collections::HashMap;

/// A note waiting to be embedded.
#[derive(Debug, Clone)]
pub struct Pending {
    pub id: i64,
    /// `updated_at` of the note when its passages were cut. If it changed by the time the
    /// vectors are ready, they are thrown away and the note is picked up again.
    pub updated_at: String,
    pub passages: Vec<String>,
}

/// Notes with no vectors yet, or whose text changed since, or that were embedded by another model.
pub fn pending(conn: &Connection, model: &str, limit: i64) -> rusqlite::Result<Vec<Pending>> {
    let mut stmt = conn.prepare(
        "SELECT i.id FROM items i LEFT JOIN item_embeddings e ON e.item_id = i.id
         WHERE i.origin = 'capture'
           AND (e.item_id IS NULL OR e.item_updated_at != i.updated_at OR e.model != ?1)
         ORDER BY i.id DESC LIMIT ?2",
    )?;
    let ids: Vec<i64> = stmt.query_map(params![model, limit], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for id in ids {
        if let Some(item) = db::get_item(conn, id)? {
            out.push(Pending { id, updated_at: item.updated_at.clone(), passages: chunk::chunks(&item) });
        }
    }
    Ok(out)
}

/// Saves the vectors of one note. Returns false, saving nothing, if the note was edited or
/// deleted while the vectors were being made.
pub fn store(conn: &mut Connection, p: &Pending, model: &str, vectors: &[Vec<f32>]) -> rusqlite::Result<bool> {
    if vectors.len() != p.passages.len() {
        return Ok(false);
    }
    let tx = conn.transaction()?;
    let current: Option<String> =
        tx.query_row("SELECT updated_at FROM items WHERE id = ?1", [p.id], |r| r.get(0)).ok();
    if current.as_deref() != Some(p.updated_at.as_str()) {
        return Ok(false);
    }
    tx.execute("DELETE FROM item_chunks WHERE item_id = ?1", [p.id])?;
    {
        let mut ins = tx.prepare("INSERT INTO item_chunks (item_id, ord, vec) VALUES (?1, ?2, ?3)")?;
        for (ord, v) in vectors.iter().enumerate() {
            ins.execute(params![p.id, ord as i64, rank::to_blob(v)])?;
        }
    }
    tx.execute(
        "INSERT INTO item_embeddings (item_id, item_updated_at, model, embedded_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(item_id) DO UPDATE SET item_updated_at = ?2, model = ?3, embedded_at = ?4",
        params![p.id, p.updated_at, model, db::now()],
    )?;
    tx.commit()?;
    Ok(true)
}

/// Embeds every note that needs it, right now. The app does this in a background worker; tests
/// and measurements call this instead.
#[cfg(test)]
pub fn index_all(conn: &mut Connection, embedder: &dyn super::TextEmbedder) -> Result<usize, String> {
    let mut done = 0;
    loop {
        let batch = pending(conn, embedder.model_id(), 16).map_err(|e| e.to_string())?;
        if batch.is_empty() {
            return Ok(done);
        }
        for p in &batch {
            let vectors = embedder.embed_passages(&p.passages)?;
            store(conn, p, embedder.model_id(), &vectors).map_err(|e| e.to_string())?;
            done += 1;
        }
    }
}

/// (notes embedded and up to date, notes that should be embedded).
pub fn progress(conn: &Connection, model: &str) -> rusqlite::Result<(i64, i64)> {
    conn.query_row(
        "SELECT COALESCE(SUM(e.item_id IS NOT NULL AND e.model = ?1 AND e.item_updated_at = i.updated_at), 0), COUNT(*)
         FROM items i LEFT JOIN item_embeddings e ON e.item_id = i.id WHERE i.origin = 'capture'",
        [model],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

/// Throws every vector away (search by meaning turned off, or the model changed).
pub fn forget_all(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("DELETE FROM item_chunks; DELETE FROM item_embeddings;")
}

/// Notes close enough in meaning to `query` to show in the search popup, best first, with a
/// plain beginning of the note as the snippet.
pub fn similar_hits(
    conn: &Connection,
    model: &dyn super::TextEmbedder,
    query: &[f32],
    scope: Scope,
    limit: usize,
) -> rusqlite::Result<Vec<db::SearchHit>> {
    let floor = model.min_similarity();
    let mut out = Vec::new();
    for (id, similarity) in search(conn, model.model_id(), query, scope, limit)? {
        if similarity < floor {
            break; // sorted best first
        }
        if let Some(item) = db::get_item(conn, id)? {
            let plain = crate::markdown::strip_image_refs(&item.content);
            let one_line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut snippet: String = one_line.chars().take(200).collect();
            if one_line.chars().count() > 200 {
                snippet.push('…');
            }
            out.push(db::SearchHit { item, snippet });
        }
    }
    Ok(out)
}

/// The notes closest in meaning to `query`, best first, with their similarity (the best passage
/// of each note counts). Notes with no vectors from `model` are not considered.
pub fn search(conn: &Connection, model: &str, query: &[f32], scope: Scope, limit: usize) -> rusqlite::Result<Vec<(i64, f32)>> {
    let scope_sql = match scope {
        Scope::Everything => "",
        Scope::Inbox => "AND i.project_id IS NULL",
        Scope::Project(_) => "AND i.project_id = ?2",
    };
    let sql = format!(
        "SELECT c.item_id, c.vec FROM item_chunks c
         JOIN item_embeddings e ON e.item_id = c.item_id AND e.model = ?1
         JOIN items i ON i.id = c.item_id
         WHERE i.origin = 'capture' {scope_sql}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut best: HashMap<i64, f32> = HashMap::new();
    let mut visit = |r: &rusqlite::Row| -> rusqlite::Result<()> {
        let id: i64 = r.get(0)?;
        let blob: Vec<u8> = r.get(1)?;
        if let Some(v) = rank::from_blob(&blob, query.len()) {
            let s = rank::dot(query, &v);
            let e = best.entry(id).or_insert(f32::MIN);
            if s > *e {
                *e = s;
            }
        }
        Ok(())
    };
    let mut rows = match scope {
        Scope::Project(id) => stmt.query(params![model, id])?,
        _ => stmt.query(params![model])?,
    };
    while let Some(r) = rows.next()? {
        visit(r)?;
    }
    drop(rows);
    let mut out: Vec<(i64, f32)> = best.into_iter().collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    out.truncate(limit);
    Ok(out)
}
