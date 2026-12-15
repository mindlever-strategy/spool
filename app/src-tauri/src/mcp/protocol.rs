//! The Model Context Protocol over JSON-RPC 2.0. One message per line, as in the stdio
//! transport, so the bridge can copy bytes in both directions without understanding them.

use super::{Host, tools};
use serde_json::{Value, json};

const SUPPORTED_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "RecallOS is the user's personal memory: short notes (decisions, facts, preferences, \
snippets) they kept from past AI chats and their own work, grouped into projects. Call recall before answering \
questions about the user's projects, past decisions or preferences. Save a memory only when the user asks you \
to, or agrees when you offer; never save whole conversations.";

/// State of one client connection.
#[derive(Debug, Default)]
pub struct Session {
    /// The AI app's own name, from `initialize`. Recorded as the source of what it saves.
    pub client_name: String,
    pub verifier: Option<String>,
}

/// A client name that is safe to store and show: printable, trimmed, at most 40 characters.
fn clean_client_name(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let cleaned: String = cleaned.trim().chars().take(40).collect();
    if cleaned.is_empty() {
        "AI app".to_string()
    } else {
        cleaned
    }
}

fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn error(id: &Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

/// Longest message accepted. A save is at most 20,000 characters, so this leaves ample room.
pub const MAX_LINE_BYTES: usize = 1 << 20;

#[derive(Debug, PartialEq)]
pub enum LineRead {
    Eof,
    Line,
    /// The message was longer than the limit; the rest of it was read and thrown away.
    TooLong,
}

/// Reads one newline-terminated message into `buf` (without the newline) without ever holding
/// more than `max` bytes of it.
pub fn read_line_limited<R: std::io::BufRead>(r: &mut R, buf: &mut Vec<u8>, max: usize) -> std::io::Result<LineRead> {
    use std::io::{BufRead, Read};
    buf.clear();
    let n = r.by_ref().take(max as u64 + 1).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(LineRead::Eof);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        return Ok(LineRead::Line);
    }
    if buf.len() > max {
        // Skip to the end of this oversized message so the next one starts clean.
        let mut sink = Vec::new();
        loop {
            sink.clear();
            let n = r.by_ref().take(64 * 1024).read_until(b'\n', &mut sink)?;
            if n == 0 || sink.last() == Some(&b'\n') {
                break;
            }
        }
        buf.clear();
        return Ok(LineRead::TooLong);
    }
    Ok(LineRead::Line) // the last message, with no newline before the end of the stream
}

/// Serves one client until it disconnects. Every line in gets exactly one line out: the answer,
/// or an empty line for a notification (which has no answer). That keeps the bridge simple:
/// it sends a line, waits for a line, and drops the empty ones. (A Windows pipe handle does
/// one blocking call at a time, so a bridge that read and wrote at once would stall.)
pub fn serve<R: std::io::BufRead, W: std::io::Write>(
    host: &dyn Host,
    mut reader: R,
    mut writer: W,
) -> std::io::Result<()> {
    let mut session = Session::default();
    let mut buf = Vec::new();
    loop {
        let response = match read_line_limited(&mut reader, &mut buf, MAX_LINE_BYTES)? {
            LineRead::Eof => return Ok(()),
            LineRead::TooLong => Some(error(&Value::Null, -32600, "Message too large.")),
            LineRead::Line => {
                let text = String::from_utf8_lossy(&buf);
                if text.trim().is_empty() {
                    None
                } else {
                    handle_line(host, &mut session, &text)
                }
            }
        };
        writer.write_all(response.as_deref().unwrap_or("").as_bytes())?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
}

/// Handles one incoming line. Returns the response line, or None for a notification (which has
/// no answer) and for anything that is not a request.
pub fn handle_line(host: &dyn Host, session: &mut Session, line: &str) -> Option<String> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(error(&Value::Null, -32700, "Parse error: not valid JSON.")),
    };
    let Value::Object(obj) = &msg else {
        return Some(error(
            &Value::Null,
            -32600,
            "Invalid request: expected one JSON object per line.",
        ));
    };
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return None; // a response or something else we never asked for
    };
    let Some(id) = obj.get("id").filter(|v| !v.is_null()) else {
        return None; // notification: initialized, cancelled, ...
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    if !host.access().is_on() {
        return Some(error(id, -32000, "AI app access is turned off in RecallOS Settings."));
    }

    // Only the local bridge sends this private preamble, before relaying stdio.
    if method == "recallos/pair" {
        session.verifier = None;
        let key = super::grants::digest(params["secret"].as_str().unwrap_or_default());
        if !super::grants::mark_connected(&host.db(), &key) {
            return Some(error(id, -32001, super::grants::DENIED));
        }
        session.verifier = Some(key);
        return Some(ok(id, json!({})));
    }
    let mut access = host.access();
    if host.needs_pairing() {
        let Some(key) = session.verifier.as_deref() else {
            return Some(error(id, -32001, super::grants::DENIED));
        };
        let Ok(grant) = super::grants::lookup(&host.db(), key) else {
            return Some(error(id, -32001, super::grants::DENIED));
        };
        if !grant.can_write {
            access = crate::config::McpAccess::ReadOnly;
        }
    }

    Some(match method {
        "initialize" => {
            if let Some(name) = params.pointer("/clientInfo/name").and_then(Value::as_str) {
                session.client_name = clean_client_name(name);
            }
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = SUPPORTED_VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&SUPPORTED_VERSIONS[1]);
            ok(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "recallos", "title": "RecallOS", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS
                }),
            )
        }
        "ping" => ok(id, json!({})),
        "tools/list" => ok(id, json!({"tools": tools::definitions(access)})),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "Invalid params: \"name\" is required."));
            };
            let empty = json!({});
            let args = match params.get("arguments") {
                None | Some(Value::Null) => &empty,
                Some(v @ Value::Object(_)) => v,
                Some(_) => return Some(error(id, -32602, "Invalid params: \"arguments\" must be an object.")),
            };
            let client = if session.client_name.is_empty() {
                "AI app"
            } else {
                session.client_name.as_str()
            };
            let out = tools::dispatch(host, session.verifier.as_deref(), client, name, args);
            ok(
                id,
                json!({"content": [{"type": "text", "text": out.text}], "isError": out.is_error}),
            )
        }
        _ => error(id, -32601, "Method not found."),
    })
}
