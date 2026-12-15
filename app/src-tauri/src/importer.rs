//! Imports the official data exports from ChatGPT and Claude (the .zip or its conversations.json).
//! Each assistant reply becomes one searchable item, with the question that prompted it.

use crate::db::ImportedMessage;
use serde::Serialize;
use serde_json::Value;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct ImportReport {
    pub format: String,
    pub conversations: usize,
    pub messages: usize,
    pub added: usize,
}

/// Largest amount of JSON read from an export in total. A real export of years of chats is a
/// few hundred MB at most; the cap stops a hostile or broken zip from filling memory.
const MAX_JSON_BYTES: u64 = 600 * 1024 * 1024;

/// ChatGPT writes `conversations.json`, newer exports split it into `conversations-000.json`,
/// `conversations-001.json`, and so on. Claude writes `conversations.json`.
fn is_conversation_file(name: &str) -> bool {
    if name.starts_with("__MACOSX/") {
        return false;
    }
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).to_ascii_lowercase();
    base == "conversations.json" || (base.starts_with("conversations-") && base.ends_with(".json"))
}

/// Reads at most `limit` bytes as UTF-8. The size a zip entry declares can be false, so the
/// limit is enforced on what is actually read.
fn read_limited(r: impl Read, limit: u64, what: &str) -> Result<String, String> {
    let mut buf = Vec::new();
    r.take(limit + 1).read_to_end(&mut buf).map_err(|e| format!("Could not read {what}: {e}"))?;
    if buf.len() as u64 > limit {
        return Err(format!("{what} is larger than the {} MB import limit", limit / (1024 * 1024)));
    }
    String::from_utf8(buf).map_err(|_| format!("{what} is not valid UTF-8 text"))
}

fn parse_conversations(text: &str, what: &str) -> Result<Vec<Value>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("{what} is not valid JSON: {e}"))?;
    match v {
        Value::Array(items) => Ok(items),
        _ => Err(format!("{what} should contain a list of conversations")),
    }
}

/// Reads every conversation file inside a zip (any folder depth, any number of shards).
fn read_zip(file: impl Read + std::io::Seek, max_bytes: u64) -> Result<Vec<Value>, String> {
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Not a readable zip: {e}"))?;
    let mut names: Vec<String> = (0..zip.len())
        .filter_map(|i| zip.by_index(i).ok().filter(|f| f.is_file()).map(|f| f.name().to_string()))
        .filter(|n| is_conversation_file(n))
        .collect();
    if names.is_empty() {
        return Err("No conversations.json inside the zip".into());
    }
    names.sort();
    let mut remaining = max_bytes;
    let mut all = Vec::new();
    for name in names {
        let entry = zip.by_name(&name).map_err(|e| format!("Could not open {name}: {e}"))?;
        if entry.size() > remaining {
            return Err(format!("{name} is larger than the {} MB import limit", max_bytes / (1024 * 1024)));
        }
        let text = read_limited(entry, remaining, &name)?;
        remaining = remaining.saturating_sub(text.len() as u64);
        all.extend(parse_conversations(&text, &name)?);
    }
    Ok(all)
}

pub fn read_export(path: &Path) -> Result<Value, String> {
    read_export_limited(path, MAX_JSON_BYTES)
}

fn read_export_limited(path: &Path, max_bytes: u64) -> Result<Value, String> {
    let is_zip = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let f = std::fs::File::open(path).map_err(|e| format!("Could not open the file: {e}"))?;
    let conversations = if is_zip {
        read_zip(f, max_bytes)?
    } else {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "The file".into());
        parse_conversations(&read_limited(f, max_bytes, &name)?, &name)?
    };
    Ok(Value::Array(conversations))
}
pub fn parse(v: &Value) -> Result<(String, usize, Vec<ImportedMessage>), String> {
    let convs = v.as_array().ok_or("Expected a list of conversations")?;
    let first = convs.iter().find(|c| c.is_object());
    match first {
        None => Ok(("empty".into(), 0, vec![])),
        Some(c) if c.get("mapping").is_some() => Ok(("ChatGPT".into(), convs.len(), parse_chatgpt(convs))),
        Some(c) if c.get("chat_messages").is_some() => Ok(("Claude".into(), convs.len(), parse_claude(convs))),
        Some(_) => Err("Unrecognized export: expected a ChatGPT or Claude conversations.json".into()),
    }
}

fn local_from_unix(secs: f64) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%dT%H:%M:%S%:z").to_string())
        .unwrap_or_else(crate::db::now)
}

fn local_from_iso(s: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%dT%H:%M:%S%:z").to_string())
        .unwrap_or_else(|_| crate::db::now())
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

// ---------- ChatGPT ----------

fn chatgpt_text(msg: &Value) -> String {
    let content = &msg["content"];
    match content.get("parts").and_then(Value::as_array) {
        Some(parts) => parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n").trim().to_string(),
        None => str_of(content, "text").trim().to_string(),
    }
}

/// Follows the conversation's active branch from `current_node` back to the root.
fn chatgpt_thread(conv: &Value) -> Vec<(String, Value)> {
    let Some(mapping) = conv.get("mapping").and_then(Value::as_object) else { return vec![] };
    let mut out = Vec::new();
    let mut node_id = conv.get("current_node").and_then(Value::as_str).map(String::from);
    let mut guard = 0;
    while let Some(id) = node_id {
        guard += 1;
        if guard > 100_000 {
            break;
        }
        let Some(node) = mapping.get(&id) else { break };
        if let Some(m) = node.get("message").filter(|m| m.is_object()) {
            out.push((id.clone(), m.clone()));
        }
        node_id = node.get("parent").and_then(Value::as_str).map(String::from);
    }
    if out.is_empty() {
        // No active-branch pointer: fall back to every message by time.
        out = mapping
            .iter()
            .filter_map(|(id, n)| n.get("message").filter(|m| m.is_object()).map(|m| (id.clone(), m.clone())))
            .collect();
        out.sort_by(|a, b| {
            let ta = a.1["create_time"].as_f64().unwrap_or(0.0);
            let tb = b.1["create_time"].as_f64().unwrap_or(0.0);
            tb.partial_cmp(&ta).unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    out.reverse();
    out
}

fn parse_chatgpt(convs: &[Value]) -> Vec<ImportedMessage> {
    let mut out = Vec::new();
    for conv in convs {
        let conv_id = {
            let id = str_of(conv, "id");
            if id.is_empty() { str_of(conv, "conversation_id") } else { id }
        };
        let title = match str_of(conv, "title") { "" => "Untitled chat", t => t };
        let conv_time = conv["create_time"].as_f64().unwrap_or(0.0);
        let mut last_user = String::new();
        for (node_id, msg) in chatgpt_thread(conv) {
            let role = msg.pointer("/author/role").and_then(Value::as_str).unwrap_or("");
            let text = chatgpt_text(&msg);
            if text.is_empty() {
                continue;
            }
            match role {
                "user" => last_user = text,
                "assistant" => {
                    let msg_id = match str_of(&msg, "id") { "" => node_id.as_str(), id => id };
                    let t = msg["create_time"].as_f64().unwrap_or(conv_time);
                    out.push(ImportedMessage {
                        external_id: format!("chatgpt:{conv_id}:{msg_id}"),
                        origin: "chatgpt",
                        content: text,
                        prompt: last_user.clone(),
                        title: title.to_string(),
                        source_app: "ChatGPT".into(),
                        source_url: if conv_id.is_empty() {
                            String::new()
                        } else {
                            format!("https://chatgpt.com/c/{conv_id}")
                        },
                        created_at: local_from_unix(t),
                    });
                }
                _ => {}
            }
        }
    }
    out
}

// ---------- Claude ----------

fn claude_text(msg: &Value) -> String {
    let blocks: Vec<&str> = msg
        .get("content")
        .and_then(Value::as_array)
        .map(|bs| {
            bs.iter()
                .filter(|b| str_of(b, "type") == "text")
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let joined = blocks.join("\n").trim().to_string();
    if joined.is_empty() { str_of(msg, "text").trim().to_string() } else { joined }
}

fn parse_claude(convs: &[Value]) -> Vec<ImportedMessage> {
    let mut out = Vec::new();
    for conv in convs {
        let conv_id = str_of(conv, "uuid");
        let title = match str_of(conv, "name") { "" => "Untitled chat", t => t };
        let mut last_user = String::new();
        let Some(msgs) = conv.get("chat_messages").and_then(Value::as_array) else { continue };
        for (i, msg) in msgs.iter().enumerate() {
            let text = claude_text(msg);
            if text.is_empty() {
                continue;
            }
            match str_of(msg, "sender") {
                "human" => last_user = text,
                "assistant" => {
                    let msg_id = match str_of(msg, "uuid") { "" => i.to_string(), id => id.to_string() };
                    out.push(ImportedMessage {
                        external_id: format!("claude:{conv_id}:{msg_id}"),
                        origin: "claude",
                        content: text,
                        prompt: last_user.clone(),
                        title: title.to_string(),
                        source_app: "Claude".into(),
                        source_url: if conv_id.is_empty() {
                            String::new()
                        } else {
                            format!("https://claude.ai/chat/{conv_id}")
                        },
                        created_at: local_from_iso(str_of(msg, "created_at")),
                    });
                }
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chatgpt_follows_active_branch() {
        let v = json!([{
            "id": "c1", "title": "GPU deals", "create_time": 1700000000.0, "current_node": "a2",
            "mapping": {
                "root": {"message": null, "parent": null},
                "u1": {"parent": "root", "message": {"id": "u1", "author": {"role": "user"}, "content": {"content_type": "text", "parts": ["Who rents GPUs?"]}}},
                "a1": {"parent": "u1", "message": {"id": "a1", "author": {"role": "assistant"}, "content": {"content_type": "text", "parts": ["Old branch answer"]}}},
                "a2": {"parent": "u1", "message": {"id": "a2", "create_time": 1700000100.0, "author": {"role": "assistant"}, "content": {"content_type": "text", "parts": ["Lambda and others"]}}}
            }
        }]);
        let (fmt, n, msgs) = parse(&v).unwrap();
        assert_eq!((fmt.as_str(), n, msgs.len()), ("ChatGPT", 1, 1));
        assert_eq!(msgs[0].content, "Lambda and others");
        assert_eq!(msgs[0].prompt, "Who rents GPUs?");
        assert_eq!(msgs[0].source_url, "https://chatgpt.com/c/c1");
    }

    #[test]
    fn claude_pairs_question_and_answer() {
        let v = json!([{
            "uuid": "k1", "name": "Tauri setup",
            "chat_messages": [
                {"uuid": "m1", "sender": "human", "text": "How do tray icons work?", "created_at": "2026-11-01T10:00:00Z"},
                {"uuid": "m2", "sender": "assistant", "text": "", "content": [{"type": "text", "text": "Use TrayIconBuilder."}], "created_at": "2026-11-01T10:00:05Z"}
            ]
        }]);
        let (fmt, _, msgs) = parse(&v).unwrap();
        assert_eq!(fmt, "Claude");
        assert_eq!(msgs[0].content, "Use TrayIconBuilder.");
        assert_eq!(msgs[0].prompt, "How do tray icons work?");
        assert_eq!(msgs[0].external_id, "claude:k1:m2");
    }

    #[test]
    fn rejects_unknown_shape() {
        assert!(parse(&json!([{"foo": 1}])).is_err());
        assert!(parse(&json!({"foo": 1})).is_err());
    }

    // ---- reading exports ----

    fn make_zip(files: &[(&str, &str)]) -> std::io::Cursor<Vec<u8>> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        let mut c = w.finish().unwrap();
        c.set_position(0);
        c
    }

    const ONE_CHAT: &str = r#"[{"id":"c1","title":"T","mapping":{}}]"#;

    #[test]
    fn sharded_and_nested_files_are_merged_and_junk_is_skipped() {
        let z = make_zip(&[
            ("export/conversations-000.json", ONE_CHAT),
            ("export/conversations-001.json", ONE_CHAT),
            ("export/user.json", "{}"),
            ("__MACOSX/conversations.json", "not json at all"),
        ]);
        assert_eq!(read_zip(z, 1 << 20).unwrap().len(), 2);
    }

    #[test]
    fn plain_conversations_json_in_a_zip_still_works() {
        let z = make_zip(&[("conversations.json", ONE_CHAT)]);
        assert_eq!(read_zip(z, 1 << 20).unwrap().len(), 1);
    }

    #[test]
    fn zip_without_conversations_is_rejected_clearly() {
        let z = make_zip(&[("readme.txt", "hi")]);
        assert!(read_zip(z, 1 << 20).unwrap_err().contains("No conversations.json"));
    }

    #[test]
    fn oversized_json_is_rejected() {
        let big = format!("[{}]", vec!["{}"; 200].join(","));
        let z = make_zip(&[("conversations.json", big.as_str())]);
        assert!(read_zip(z, 100).unwrap_err().contains("import limit"));
        // The limit also holds when the declared size cannot be trusted.
        assert!(read_limited(std::io::Cursor::new(vec![b'a'; 500]), 100, "x").unwrap_err().contains("import limit"));
        assert_eq!(read_limited(std::io::Cursor::new(b"[]".to_vec()), 100, "x").unwrap(), "[]");
    }

    #[test]
    fn malformed_json_names_the_file_and_position() {
        let z = make_zip(&[("a/conversations-000.json", "[{\"id\": ")]);
        let e = read_zip(z, 1 << 20).unwrap_err();
        assert!(e.contains("conversations-000.json") && e.contains("not valid JSON") && e.contains("line"), "{e}");
    }

    #[test]
    fn a_json_object_instead_of_a_list_is_rejected() {
        let z = make_zip(&[("conversations.json", "{\"a\":1}")]);
        assert!(read_zip(z, 1 << 20).unwrap_err().contains("list of conversations"));
    }

    #[test]
    fn read_export_works_on_a_plain_json_file_and_reports_missing_files() {
        let dir = std::env::temp_dir().join(format!("recallos-imp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("conversations.json");
        std::fs::write(&p, ONE_CHAT).unwrap();
        assert_eq!(read_export(&p).unwrap().as_array().unwrap().len(), 1);
        assert!(read_export(&dir.join("nope.json")).unwrap_err().contains("Could not open"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- regression: importing into the rich-capture database (Req 12.1, 12.4, 12.5, 12.6) ----

    /// Opens a fresh database in its own temp folder; the folder is removed by the caller.
    fn temp_db(tag: &str) -> (std::path::PathBuf, rusqlite::Connection) {
        let dir = std::env::temp_dir().join(format!("recallos-imp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::db::open(&dir.join("recallos.db")).unwrap();
        (dir, conn)
    }

    /// Message text with characters that a Markdown pipeline could change: markup, HTML,
    /// entities, edge whitespace, CRLF, tabs, multi-byte text, and a backtick fence.
    const AWKWARD: &str = "  # Title <b>x</b> &amp; *y* _z_ [l](http://e.x) | a | b |\r\n\ttab\u{00A0}nbsp \u{1F600} caf\u{e9}\n```rust\nlet a = 1;\n```\n\n\n  ";

    fn chatgpt_fixture() -> Value {
        // One conversation, two assistant replies. Reply a2 appears twice in the file
        // (same conversation id twice) to exercise duplicate handling.
        let conv = json!({
            "id": "c1", "title": "Fixture", "create_time": 1700000000.0, "current_node": "a2",
            "mapping": {
                "root": {"message": null, "parent": null},
                "u1": {"parent": "root", "message": {"id": "u1", "author": {"role": "user"}, "content": {"parts": ["Q1"]}}},
                "a1": {"parent": "u1", "message": {"id": "a1", "author": {"role": "assistant"}, "content": {"parts": ["First answer"]}}},
                "u2": {"parent": "a1", "message": {"id": "u2", "author": {"role": "user"}, "content": {"parts": ["Q2"]}}},
                "a2": {"parent": "u2", "message": {"id": "a2", "author": {"role": "assistant"}, "content": {"parts": ["Second answer"]}}}
            }
        });
        json!([conv.clone(), conv])
    }

    fn all_rows(conn: &rusqlite::Connection) -> Vec<(String, String, String, String)> {
        let mut s = conn
            .prepare("SELECT external_id, content, content_index, ai_status FROM items ORDER BY external_id")
            .unwrap();
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|r| r.unwrap()).collect()
    }

    fn msg(id: &str, content: &str) -> ImportedMessage {
        ImportedMessage {
            external_id: id.into(),
            origin: "claude",
            content: content.into(),
            prompt: String::new(),
            title: "T".into(),
            source_app: "Claude".into(),
            source_url: String::new(),
            created_at: "2026-01-01T00:00:00+00:00".into(),
        }
    }

    #[test]
    fn imported_text_is_stored_unchanged_and_indexed() {
        let (dir, mut conn) = temp_db("text");
        let m = vec![
            msg("claude:k:1", AWKWARD),
            msg("claude:k:2", ""),
            msg("claude:k:3", "plain words here"),
        ];
        assert_eq!(crate::db::insert_imported(&mut conn, &m).unwrap(), 3);
        for row in all_rows(&conn) {
            let src = m.iter().find(|x| x.external_id == row.0).unwrap();
            assert_eq!(row.1.as_bytes(), src.content.as_bytes(), "content changed for {}", row.0);
            assert_eq!(row.2, crate::markdown::strip_image_refs(&src.content), "content_index for {}", row.0);
            assert_eq!(row.3, "none");
        }
        let plain: String =
            conn.query_row("SELECT content_index FROM items WHERE external_id='claude:k:3'", [], |r| r.get(0)).unwrap();
        assert_eq!(plain, "plain words here");
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn imported_text_survives_a_full_parse_and_insert() {
        // Claude text is trimmed by the parser (existing behaviour); everything inside is kept.
        let inner = AWKWARD.trim();
        let v = json!([{
            "uuid": "k1", "name": "N",
            "chat_messages": [
                {"uuid": "m1", "sender": "human", "text": "q", "created_at": "2026-11-01T10:00:00Z"},
                {"uuid": "m2", "sender": "assistant", "text": inner, "created_at": "2026-11-01T10:00:05Z"}
            ]
        }]);
        let (_, _, msgs) = parse(&v).unwrap();
        let (dir, mut conn) = temp_db("parse");
        crate::db::insert_imported(&mut conn, &msgs).unwrap();
        let got: String = conn.query_row("SELECT content FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(got, inner);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_image_reference_keeps_text_and_creates_no_image_rows() {
        let (dir, mut conn) = temp_db("img");
        let text = "Before ![chart](recall-image:0123456789abcdef0123456789abcdef.png) after";
        let m = vec![msg("claude:k:img", text)];
        assert_eq!(crate::db::insert_imported(&mut conn, &m).unwrap(), 1);
        let (content, idx): (String, String) = conn
            .query_row("SELECT content, content_index FROM items", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(content, text);
        assert!(!idx.contains("0123456789abcdef"), "file name must not be searchable: {idx}");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM item_images", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_result_set_for_a_fixed_fixture_is_stable() {
        let (_, _, msgs) = parse(&chatgpt_fixture()).unwrap();
        // The fixture repeats a conversation, so the parser yields 4 messages for 2 distinct ids.
        assert_eq!(msgs.len(), 4);
        let (dir, mut conn) = temp_db("dup");
        assert_eq!(crate::db::insert_imported(&mut conn, &msgs).unwrap(), 2);
        let ids: Vec<String> = all_rows(&conn).into_iter().map(|r| r.0).collect();
        assert_eq!(ids, vec!["chatgpt:c1:a1", "chatgpt:c1:a2"]);
        // Importing the same export again adds nothing and changes nothing.
        let before = all_rows(&conn);
        assert_eq!(crate::db::insert_imported(&mut conn, &msgs).unwrap(), 0);
        assert_eq!(all_rows(&conn), before);
        // Same content under a different external id is still a new row (id-based dedup only).
        let other = vec![msg("claude:z:1", "First answer")];
        assert_eq!(crate::db::insert_imported(&mut conn, &other).unwrap(), 1);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_queues_nothing_for_ai_tagging() {
        let (_, _, msgs) = parse(&chatgpt_fixture()).unwrap();
        let (dir, mut conn) = temp_db("ai");
        crate::db::insert_imported(&mut conn, &msgs).unwrap();
        crate::db::insert_imported(&mut conn, &[msg("claude:k:9", AWKWARD)]).unwrap();
        let not_none: i64 =
            conn.query_row("SELECT COUNT(*) FROM items WHERE ai_status != 'none'", [], |r| r.get(0)).unwrap();
        assert_eq!(not_none, 0);
        assert!(crate::db::next_pending_ai(&conn).unwrap().is_none());
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
