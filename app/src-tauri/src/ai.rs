//! Background AI pass: asks Claude for a title, summary, kind and tags for each capture.
//! Rust has no official Anthropic SDK, so this calls the Messages API over HTTP.

use serde::Deserialize;
use serde_json::{json, Value};

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// Captures longer than this are not sent; the user is told why instead of silently cutting them.
pub const MAX_CHARS: usize = 200_000;

pub const KINDS: [&str; 4] = ["Decision", "Fact", "Idea", "Other"];

const SYSTEM: &str = "You organize a personal knowledge library. The user saved a snippet, usually \
copied from an AI assistant's answer, sometimes with their own note. Describe it so they can find \
and recognize it later.\n\
- title: at most 10 words, specific, no trailing period.\n\
- summary: one or two sentences saying what the snippet concludes or contains.\n\
- kind: Decision only if the user's note or the text shows the user actually chose something; an \
AI recommending something is not a decision. Fact for information or explanations, Idea for \
proposals and possibilities, Other otherwise.\n\
- tags: 2 to 5 short lowercase topic tags.";

/// What the AI tagger sends for one item (Req 11.2-11.5). No image bytes and no image
/// reference ever reach the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiInput {
    /// Nothing to send: an image-only item with no note and no source. Stored as `no_text`.
    Skip,
    Send { content: String, note: String, source: String },
}

/// Picks the request input for an item. Text items are sent exactly as stored. Items with
/// image references send their text with the references removed; image-only items send only
/// their note and source.
pub fn ai_input(item: &crate::db::Item, source: &str) -> AiInput {
    let stripped = crate::markdown::strip_image_refs(&item.content);
    let collapsed = item.content.split_whitespace().collect::<Vec<_>>().join(" ");
    // `strip_image_refs` also collapses whitespace; keep the stored layout when it removed nothing.
    let content = if stripped == collapsed { item.content.clone() } else { stripped };
    if !content.trim().is_empty() {
        return AiInput::Send { content, note: item.note.clone(), source: source.to_string() };
    }
    if item.note.trim().is_empty() && source.trim().is_empty() {
        return AiInput::Skip;
    }
    AiInput::Send { content: String::new(), note: item.note.clone(), source: source.to_string() }
}

#[derive(Debug, Deserialize)]
pub struct Enrichment {
    pub title: String,
    pub summary: String,
    pub kind: String,
    pub tags: Vec<String>,
}

/// Models that accept the server-side refusal fallback.
fn supports_fallback(model: &str) -> bool {
    ["claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5", "claude-fable-5-2", "claude-fable-5-1"]
        .contains(&model)
}

pub fn request_body(model: &str, content: &str, note: &str, source: &str) -> Value {
    let mut user = String::new();
    if !source.is_empty() {
        user.push_str(&format!("<source>{source}</source>\n"));
    }
    if !note.trim().is_empty() {
        user.push_str(&format!("<user_note>{note}</user_note>\n"));
    }
    // An image-only item has no snippet text: only the note and source are sent.
    if !content.is_empty() {
        user.push_str(&format!("<snippet>\n{content}\n</snippet>"));
    }

    let mut body = json!({
        "model": model,
        "max_tokens": 4000,
        "system": SYSTEM,
        "output_config": {
            "effort": "low",
            "format": {
                "type": "json_schema",
                "schema": {
                    "type": "object",
                    "properties": {
                        "title": {"type": "string"},
                        "summary": {"type": "string"},
                        "kind": {"type": "string", "enum": KINDS},
                        "tags": {"type": "array", "items": {"type": "string"}}
                    },
                    "required": ["title", "summary", "kind", "tags"],
                    "additionalProperties": false
                }
            }
        },
        "messages": [{"role": "user", "content": user}]
    });
    if supports_fallback(model) {
        body["fallbacks"] = json!("default");
    }
    body
}

pub fn parse_response(v: &Value) -> Result<Enrichment, String> {
    if v.get("type").and_then(Value::as_str) == Some("error") {
        let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("unknown error");
        return Err(format!("API error: {msg}"));
    }
    match v.get("stop_reason").and_then(Value::as_str) {
        Some("refusal") => {
            let cat = v.pointer("/stop_details/category").and_then(Value::as_str).unwrap_or("unspecified");
            return Err(format!("Claude declined to process this snippet (category: {cat})"));
        }
        Some("max_tokens") => return Err("Response was cut off (max_tokens)".into()),
        _ => {}
    }
    let text = v
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().find_map(|b| {
                (b.get("type").and_then(Value::as_str) == Some("text"))
                    .then(|| b.get("text").and_then(Value::as_str))
                    .flatten()
            })
        })
        .ok_or("No text block in response")?;
    let mut e: Enrichment = serde_json::from_str(text).map_err(|err| format!("Bad JSON from model: {err}"))?;
    if !KINDS.contains(&e.kind.as_str()) {
        e.kind = "Other".into();
    }
    e.tags.truncate(6);
    Ok(e)
}

/// What to check when the API turns a request down. The model name, API version and beta
/// header are constants at the top of this file and can be wrong for a given account.
fn rejection_hint(status: u16) -> &'static str {
    match status {
        400 | 404 => " (check the model name in Settings; if it is correct, the API version or request fields in ai.rs may be outdated)",
        401 | 403 => " (check the API key in Settings)",
        429 => " (rate limited; use Retry later)",
        500..=599 => " (the API had a problem; use Retry later)",
        _ => "",
    }
}

pub async fn enrich(
    client: &reqwest::Client,
    api_key: &str,
    model: &str,
    content: &str,
    note: &str,
    source: &str,
) -> Result<Enrichment, String> {
    if content.chars().count() > MAX_CHARS {
        return Err(format!("Snippet is longer than {MAX_CHARS} characters; not sent to Claude"));
    }
    let mut req = client
        .post(API_URL)
        .header("x-api-key", api_key)
        .header("anthropic-version", API_VERSION)
        .header("content-type", "application/json");
    if supports_fallback(model) {
        req = req.header("anthropic-beta", FALLBACK_BETA);
    }
    let resp = req
        .json(&request_body(model, content, note, source))
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status();
    let v: Value = resp.json().await.map_err(|e| format!("HTTP {status}: unreadable response ({e})"))?;
    if !status.is_success() {
        let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("request failed");
        return Err(format!("HTTP {status}: {msg}{}", rejection_hint(status.as_u16())));
    }
    parse_response(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_schema_and_fallback() {
        let b = request_body("claude-opus-5-5", "text", "my note", "ChatGPT");
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert_eq!(b["fallbacks"], "default");
        assert!(b["messages"][0]["content"].as_str().unwrap().contains("<user_note>my note</user_note>"));
        let h = request_body("claude-haiku-5-5", "text", "", "");
        assert!(h.get("fallbacks").is_none());
    }

    fn item(content: &str, note: &str) -> crate::db::Item {
        crate::db::Item { content: content.into(), note: note.into(), ..Default::default() }
    }

    fn user_text(input: &AiInput) -> String {
        let AiInput::Send { content, note, source } = input else { panic!("expected Send") };
        let b = request_body("claude-opus-5-5", content, note, source);
        serde_json::to_string(&b).unwrap()
    }

    #[test]
    fn image_reference_is_removed_from_the_text() {
        let it = item("Revenue chart\n\n![Image](recall-image:0123456789abcdef0123456789abcdef.png)\n\nup 10%", "");
        let input = ai_input(&it, "ChatGPT");
        let AiInput::Send { content, .. } = &input else { panic!() };
        assert_eq!(content, "Revenue chart up 10%");
        let body = user_text(&input);
        assert!(!body.contains("recall-image") && !body.contains("0123456789abcdef"), "{body}");
    }

    #[test]
    fn image_only_item_without_note_or_source_is_skipped() {
        let it = item("![Image](recall-image:0123456789abcdef0123456789abcdef.png)", "  ");
        assert_eq!(ai_input(&it, ""), AiInput::Skip);
    }

    #[test]
    fn image_only_item_with_a_note_sends_only_note_and_source() {
        let it = item("![Image](recall-image:0123456789abcdef0123456789abcdef.png)", "Q3 sales chart");
        let input = ai_input(&it, "Claude");
        assert_eq!(input, AiInput::Send { content: String::new(), note: "Q3 sales chart".into(), source: "Claude".into() });
        let body = user_text(&input);
        assert!(body.contains("<user_note>Q3 sales chart</user_note>") && body.contains("<source>Claude</source>"));
        assert!(!body.contains("<snippet>") && !body.contains("recall-image") && !body.contains(".png"), "{body}");
    }

    #[test]
    fn normal_text_item_request_is_unchanged() {
        let content = "## Plan\n\n- step one\n- step two\n\n```rust\nfn x() {}\n```";
        let it = item(content, "mine");
        let input = ai_input(&it, "ChatGPT");
        assert_eq!(input, AiInput::Send { content: content.into(), note: "mine".into(), source: "ChatGPT".into() });
        // Byte-identical to the request built straight from the stored content, as before.
        assert_eq!(
            request_body("claude-opus-5-5", content, "mine", "ChatGPT"),
            match &input { AiInput::Send { content, note, source } => request_body("claude-opus-5-5", content, note, source), _ => unreachable!() }
        );
    }

    #[test]
    fn remote_image_alt_and_url_never_reach_the_request() {
        let it = item("See ![secret-alt](https://cdn.example.com/private/x.png) here", "");
        let body = user_text(&ai_input(&it, ""));
        assert!(!body.contains("secret-alt") && !body.contains("cdn.example.com"), "{body}");
    }

    #[test]
    fn hints_point_at_the_likely_cause() {
        assert!(rejection_hint(404).contains("model name"));
        assert!(rejection_hint(401).contains("API key"));
        assert_eq!(rejection_hint(200), "");
    }

    #[test]
    fn parses_text_block_and_refusal() {
        let ok = json!({
            "stop_reason": "end_turn",
            "content": [
                {"type": "thinking", "thinking": ""},
                {"type": "text", "text": "{\"title\":\"T\",\"summary\":\"S\",\"kind\":\"Weird\",\"tags\":[\"a\"]}"}
            ]
        });
        let e = parse_response(&ok).unwrap();
        assert_eq!((e.title.as_str(), e.kind.as_str()), ("T", "Other"));

        let refused = json!({"stop_reason": "refusal", "stop_details": {"category": "cyber"}, "content": []});
        assert!(parse_response(&refused).unwrap_err().contains("cyber"));
    }
}
