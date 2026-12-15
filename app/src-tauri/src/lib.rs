mod ai;
mod capture;
mod config;
mod db;
mod importer;
mod secrets;
mod util;
mod sanitize;
mod images;
mod markdown;
mod image_items;
mod history;
mod mcp;
mod embed;
#[cfg(test)]
mod command_tests;

use util::LockExt;
use config::{Config, PublicConfig, SettingsUpdate};
use rusqlite::Connection;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Listener, Manager, State, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

pub struct AppState {
    db: Mutex<Connection>,
    config: Mutex<Config>,
    data_dir: PathBuf,
    pending_capture: Mutex<capture::CapturePayload>,
    ai_gate: util::WorkerGate,
    secrets: Box<dyn secrets::SecretStore>,
    http: reqwest::Client,
    hotkey_errors: Mutex<Vec<String>>,
    /// Item saved by the most recent bubble drop, so it can be undone.
    last_drop: Mutex<Option<i64>>,
    /// Image staged for the save popup (hotkey image capture or Shift+drop). In memory only:
    /// no temp file and no path crosses IPC.
    pending_image: Mutex<Option<images::PreparedImage>>,
    /// Image that was on the clipboard before a capture, offered by "Use the image on the
    /// clipboard" (Req 1.6).
    pending_clipboard_image: Mutex<Option<images::PreparedImage>>,
    /// The local MCP server's pipe while AI app access is on.
    mcp: Mutex<Option<mcp::pipe::PipeServer>>,
    /// Why the MCP server could not start, shown in Settings.
    mcp_error: Mutex<Option<String>>,
    /// Search by meaning: the model, its progress and the worker that indexes notes.
    embed: embed::app::EmbedState,
}

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// What a copy puts on the clipboard. Commands take a setter so tests never touch the real
/// clipboard.
#[derive(Debug, PartialEq)]
enum ClipOut {
    Text(String),
    Image { width: usize, height: usize, rgba: Vec<u8> },
}

fn system_clipboard(out: ClipOut) -> CmdResult<()> {
    let mut c = arboard::Clipboard::new().map_err(err)?;
    match out {
        ClipOut::Text(t) => c.set_text(t).map_err(err),
        ClipOut::Image { width, height, rgba } => {
            c.set_image(arboard::ImageData { width, height, bytes: rgba.into() }).map_err(err)
        }
    }
}

// ---------------- Windows / popups ----------------

/// Appends a timestamped line to debug.log in the app data folder.
fn debug_log(app: &AppHandle, msg: &str) {
    let Ok(dir) = app.path().app_data_dir() else { return };
    util::append_log(&dir, msg);
}

#[tauri::command]
fn log_debug(app: AppHandle, msg: String) {
    debug_log(&app, &format!("ui: {msg}"));
}

/// Shows the bubble if the settings say it should be on screen but it isn't.
fn ensure_bubble(app: &AppHandle, why: &str) {
    let wanted = app.state::<AppState>().config.lock_safe().show_bubble;
    let Some(w) = app.get_webview_window("bubble") else {
        debug_log(app, &format!("ensure_bubble({why}): no bubble window"));
        return;
    };
    let visible = w.is_visible();
    let pos = w.outer_position().ok();
    let mut line = format!("ensure_bubble({why}): wanted={wanted} visible={visible:?} pos={pos:?}");
    if !wanted {
        debug_log(app, &line);
        return;
    }
    // Shown but off every screen is as good as hidden: bring it back to the main screen.
    if let (Some(p), Ok(size), Ok(monitors)) = (pos, w.outer_size(), w.available_monitors()) {
        let (cx, cy) = (p.x + size.width as i32 / 2, p.y + size.height as i32 / 2);
        let on_screen = monitors.iter().any(|m| {
            let (mp, ms) = (m.position(), m.size());
            cx >= mp.x && cy >= mp.y && cx < mp.x + ms.width as i32 && cy < mp.y + ms.height as i32
        });
        if !on_screen {
            if let Ok(Some(m)) = w.primary_monitor() {
                let (mp, ms) = (m.position(), m.size());
                let x = mp.x + ms.width as i32 - size.width as i32 - (12.0 * m.scale_factor()) as i32;
                let y = mp.y + (ms.height as f64 * 0.6) as i32;
                let moved = w.set_position(tauri::PhysicalPosition::new(x, y));
                line.push_str(&format!(" -> was off-screen, moved to {x},{y} ({moved:?})"));
            }
        }
    }
    if !matches!(visible, Ok(true)) {
        let shown = w.show();
        line.push_str(&format!(" -> show={shown:?} now_visible={:?}", w.is_visible()));
    }
    debug_log(app, &line);
}

fn show_window(app: &AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        if label != "main" {
            let _ = w.center();
        }
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn open_capture(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let grabbed = capture::grab(std::process::id());
        show_grabbed(&app, grabbed);
    });
}

/// Stages a capture's images, logs its channel failures and opens the save popup with it.
/// Any older staged image is replaced and dropped.
fn show_grabbed(app: &AppHandle, grabbed: capture::Grabbed) {
    let state = app.state::<AppState>();
    for line in &grabbed.log_lines {
        debug_log(app, line);
    }
    *state.pending_image.lock_safe() = grabbed.staged_image;
    *state.pending_clipboard_image.lock_safe() = grabbed.staged_clipboard_image;
    *state.pending_capture.lock_safe() = grabbed.payload.clone();
    let _ = app.emit_to("capture", "capture-open", grabbed.payload);
    show_window(app, "capture");
}

/// Runs dropped or pasted text and its optional HTML (`text/html` or CF_HTML) through the
/// fallback pipeline. A failed component is logged by name only (Req 8.2, 9.13).
fn convert_text(data_dir: &std::path::Path, text: &str, html: Option<&str>) -> markdown::ConvertedText {
    let fragment = html.and_then(|h| capture::cf_html::extract_fragment(h.as_bytes()));
    let converted = markdown::capture_text(fragment.as_deref(), text);
    if let Some(c) = converted.failed_component {
        util::append_log(data_dir, &format!("capture: {c} failed, saved as plain text"));
    }
    converted
}

fn open_search(app: &AppHandle) {
    let _ = app.emit_to("search", "search-open", ());
    show_window(&app, "search");
}

/// Registers both hotkeys independently, so one clash doesn't disable the other.
/// Returns one message per hotkey that could not be registered.
fn register_hotkeys(app: &AppHandle, cfg: &Config) -> Vec<String> {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut errors = Vec::new();
    let capture = cfg.capture_hotkey.parse::<Shortcut>();
    let search = cfg.search_hotkey.parse::<Shortcut>();
    if let (Ok(c), Ok(s)) = (&capture, &search) {
        if c == s {
            errors.push("Capture and search hotkeys must be different".into());
            return errors;
        }
    }
    match capture {
        Ok(sc) => {
            if let Err(e) = gs.on_shortcut(sc, |app, _sc, ev| {
                if ev.state() == ShortcutState::Pressed {
                    open_capture(app);
                }
            }) {
                errors.push(format!("Capture hotkey {} is in use by another app ({e})", cfg.capture_hotkey));
            }
        }
        Err(e) => errors.push(format!("Capture hotkey \"{}\" is not valid: {e}", cfg.capture_hotkey)),
    }
    match search {
        Ok(sc) => {
            if let Err(e) = gs.on_shortcut(sc, |app, _sc, ev| {
                if ev.state() == ShortcutState::Pressed {
                    open_search(app);
                }
            }) {
                errors.push(format!("Search hotkey {} is in use by another app ({e})", cfg.search_hotkey));
            }
        }
        Err(e) => errors.push(format!("Search hotkey \"{}\" is not valid: {e}", cfg.search_hotkey)),
    }
    errors
}

fn apply_hotkeys(app: &AppHandle, cfg: &Config) -> Vec<String> {
    let errors = register_hotkeys(app, cfg);
    for e in &errors {
        eprintln!("RecallOS: {e}");
    }
    *app.state::<AppState>().hotkey_errors.lock_safe() = errors.clone();
    errors
}

// ---------------- AI worker ----------------

/// True when the AI pass is on, a key exists and at least one capture is waiting.
fn ai_work_waiting(state: &AppState) -> bool {
    let ready = {
        let c = state.config.lock_safe();
        c.ai_enabled && c.effective_key().is_some()
    };
    ready && db::next_pending_ai(&state.db.lock_safe()).ok().flatten().is_some()
}

/// The API key to use, or `None` when AI tagging is off or no key is set: then the worker
/// stops before reading any item or making any request (Req 11.1).
fn ai_key_if_enabled(enabled: bool, key: Option<String>) -> Option<String> {
    key.filter(|k| enabled && !k.trim().is_empty())
}

/// Processes queued captures one at a time. Safe to call repeatedly; only one worker runs.
fn kick_ai(app: &AppHandle) {
    let state = app.state::<AppState>();
    if !state.ai_gate.try_start() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        loop {
            loop {
                let (enabled, key, model) = {
                    let c = state.config.lock_safe();
                    (c.ai_enabled, c.effective_key(), c.model.clone())
                };
                let Some(key) = ai_key_if_enabled(enabled, key) else { break };
                let next = db::next_pending_ai(&state.db.lock_safe()).ok().flatten();
                let Some(item) = next else { break };
                let source = if item.source_title.is_empty() {
                    item.source_app.clone()
                } else {
                    capture::friendly_source(&item.source_app, &item.source_title)
                };
                let ai::AiInput::Send { content, note, source } = ai::ai_input(&item, &source) else {
                    // Image-only, no note, no source: nothing to tag (Req 11.4). No request.
                    let stored = db::set_ai_status(&state.db.lock_safe(), item.id, "no_text", "");
                    let _ = app.emit("items-changed", item.id);
                    if let Err(e) = stored {
                        debug_log(&app, &format!("ai worker stopped: database write failed: {e}"));
                        state.ai_gate.finish(|| false);
                        return;
                    }
                    continue;
                };
                let result = ai::enrich(&state.http, &key, &model, &content, &note, &source).await;
                let stored = {
                    let conn = state.db.lock_safe();
                    match result {
                        Ok(e) => db::apply_ai(&conn, item.id, &e.title, &e.summary, &e.kind, &e.tags)
                            // The result could not be saved: mark the item failed so it is
                            // not sent to the API again and again.
                            .or_else(|e| db::set_ai_status(&conn, item.id, "error", &format!("Could not save AI result: {e}"))),
                        Err(msg) => db::set_ai_status(&conn, item.id, "error", &msg),
                    }
                };
                let _ = app.emit("items-changed", item.id);
                if let Err(e) = stored {
                    // The database itself is failing; stop instead of looping on the same item.
                    debug_log(&app, &format!("ai worker stopped: database write failed: {e}"));
                    state.ai_gate.finish(|| false);
                    return;
                }
            }
            // A capture saved after the last check but before the gate opens must not be missed.
            if !state.ai_gate.finish(|| ai_work_waiting(&state)) {
                break;
            }
        }
    });
}
// ---------------- Commands: capture & search ----------------

#[tauri::command]
fn get_pending_capture(state: State<AppState>) -> capture::CapturePayload {
    state.pending_capture.lock_safe().clone()
}

/// Saves a capture, logs it for the trial stats and queues the AI pass. `via` is how it arrived.
fn store_capture(app: &AppHandle, state: &AppState, capture: db::NewCapture, via: &str) -> CmdResult<SaveResult> {
    let ai_enabled = state.config.lock_safe().ai_enabled;
    let saved = store_capture_in(&state.db.lock_safe(), ai_enabled, capture, via)?;
    let _ = app.emit("items-changed", saved.id);
    if !saved.duplicate {
        kick_ai(app);
    }
    Ok(saved)
}

/// The database part of `store_capture`, callable from tests without a Tauri app.
fn store_capture_in(conn: &Connection, ai_enabled: bool, mut capture: db::NewCapture, via: &str) -> CmdResult<SaveResult> {
    if capture.content.trim().is_empty() {
        return Err("Nothing to save".into());
    }
    if !capture.source_title.is_empty() {
        let friendly = capture::friendly_source(&capture.source_app, &capture.source_title);
        if !friendly.is_empty() {
            capture.source_app = friendly;
        }
    }
    let ai_status = if ai_enabled { "pending" } else { "off" };
    // A project deleted while the popup was open: fall back to the Inbox.
    if let Some(pid) = capture.project_id {
        if !db::project_exists(conn, pid).map_err(err)? {
            capture.project_id = None;
        }
    }
    let (id, duplicate) = db::insert_or_find_capture(conn, &capture, ai_status).map_err(err)?;
    // A repeat is logged separately so the trial's capture count only counts new items.
    let kind = if duplicate { "duplicate" } else { "capture" };
    db::log_event(conn, kind, Some(id), &format!("{via}: {}", capture.source_app)).map_err(err)?;
    Ok(SaveResult { id, duplicate })
}

/// The capture a bubble drop saves: dropped text converted through the HTML pipeline.
fn dropped_capture(
    data_dir: &std::path::Path,
    text: &str,
    html: Option<&str>,
    url: Option<String>,
    project: Option<i64>,
    source: (String, String),
) -> db::NewCapture {
    let converted = convert_text(data_dir, text, html);
    db::NewCapture {
        content: converted.text,
        kind: "Auto".into(),
        source_app: source.0,
        source_title: source.1,
        source_url: url.unwrap_or_default(),
        project_id: project,
        ..Default::default()
    }
}

/// What saving a capture did. `duplicate` means the same text was already saved, so `id` is
/// the existing item and nothing new was created.
#[derive(Debug, Serialize)]
struct SaveResult {
    id: i64,
    duplicate: bool,
}

#[tauri::command]
fn save_capture(app: AppHandle, state: State<AppState>, capture: db::NewCapture) -> CmdResult<SaveResult> {
    store_capture(&app, &state, capture, "hotkey")
}

/// Text dropped on the floating bubble. Saved immediately; the app it was dragged from
/// is still in front during the drop, so that becomes the source.
#[tauri::command]
fn save_dropped(
    app: AppHandle,
    state: State<AppState>,
    text: String,
    html: Option<String>,
    url: Option<String>,
    project: Option<i64>,
) -> CmdResult<SaveResult> {
    let source = capture::foreground_source(std::process::id());
    let capture = dropped_capture(&state.data_dir, &text, html.as_deref(), url, project, source);
    let saved = store_capture(&app, &state, capture, "drop")?;
    remember_drop(&state.last_drop, &saved);
    Ok(saved)
}

/// Shift+drop: open the save popup with the dropped text so a note can be added.
/// `project`/`has_override` carry a one-off project picked by dropping on a bubble
/// chip; otherwise the popup falls back to the bubble's current project.
#[tauri::command]
fn open_capture_with(
    app: AppHandle,
    state: State<AppState>,
    text: String,
    html: Option<String>,
    project: Option<i64>,
    has_override: bool,
) {
    let (process, title) = capture::foreground_source(std::process::id());
    let converted = convert_text(&state.data_dir, &text, html.as_deref());
    let payload = capture::CapturePayload {
        selected: converted.text,
        plain_text_fallback: converted.plain_text_fallback,
        source_app: process,
        source_title: title,
        project_id: project,
        has_project_override: has_override,
        ..Default::default()
    };
    show_grabbed(&app, capture::Grabbed { payload, ..Default::default() });
}

// ---------------- Commands: images ----------------

fn images_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("images")
}

/// What a dropped image turns into: Markdown when its HTML has text (Req 4.4), otherwise the
/// image (Req 4.2, 4.5). The image is decoded here, outside any lock.
fn decide_dropped_image(data_dir: &std::path::Path, bytes: Vec<u8>, html: Option<&str>) -> capture::Decision {
    let fragment = html.and_then(|h| capture::cf_html::extract_fragment(h.as_bytes()));
    let snap = capture::clipboard::ClipboardSnapshot {
        text: None,
        html: fragment,
        // PNG and BMP are sniffed from the bytes; the bubble converts other types first.
        image: Some(capture::clipboard::ClipboardImage { bytes, hint: images::ImageFormatHint::Unknown }),
    };
    let decision = capture::decide(&snap);
    if let Some(c) = decision.text.failed_component {
        util::append_log(data_dir, &format!("capture: {c} failed, saved as plain text"));
    }
    decision
}

/// Saves a prepared image as an item and logs it like a text capture. The database part of
/// the image save commands, callable from tests.
fn commit_image_in(
    conn: &Connection,
    images_dir: &std::path::Path,
    ai_enabled: bool,
    prepared: &images::PreparedImage,
    mut meta: image_items::ImageMeta,
    via: &str,
) -> CmdResult<SaveResult> {
    if let Some(pid) = meta.project_id {
        if !db::project_exists(conn, pid).map_err(err)? {
            meta.project_id = None;
        }
    }
    meta.ai_status = if ai_enabled { "pending" } else { "off" }.into();
    let (id, duplicate) = image_items::commit_image(conn, images_dir, prepared, &meta)?;
    let kind = if duplicate { "duplicate" } else { "capture" };
    let source = if meta.source_title.is_empty() {
        meta.source_app.clone()
    } else {
        capture::friendly_source(&meta.source_app, &meta.source_title)
    };
    db::log_event(conn, kind, Some(id), &format!("{via}: {source}")).map_err(err)?;
    Ok(SaveResult { id, duplicate })
}

/// Saves a decided image drop: Markdown if its HTML had text, else an image item. Takes the
/// decision (already decoded) so callers decode before taking the database lock.
fn save_dropped_image_in(
    conn: &Connection,
    data_dir: &std::path::Path,
    ai_enabled: bool,
    decision: capture::Decision,
    project: Option<i64>,
    source: (String, String),
) -> CmdResult<SaveResult> {
    match decision.image {
        None => {
            let capture = db::NewCapture {
                content: decision.text.text,
                kind: "Auto".into(),
                source_app: source.0,
                source_title: source.1,
                project_id: project,
                ..Default::default()
            };
            store_capture_in(conn, ai_enabled, capture, "drop")
        }
        Some(prepared) => {
            let prepared = prepared.map_err(err)?;
            let meta = image_items::ImageMeta {
                source_app: source.0,
                source_title: source.1,
                project_id: project,
                ..Default::default()
            };
            commit_image_in(conn, &images_dir(data_dir), ai_enabled, &prepared, meta, "drop")
        }
    }
}

/// After a save: refresh the views and queue the AI pass for a new item.
fn after_save(app: &AppHandle, saved: &SaveResult) {
    let _ = app.emit("items-changed", saved.id);
    if !saved.duplicate {
        kick_ai(app);
    }
}

/// PNG bytes of the image staged for the save popup preview.
#[tauri::command]
fn get_pending_image(state: State<AppState>) -> Option<Vec<u8>> {
    state.pending_image.lock_safe().as_ref().map(|p| p.png_bytes.clone())
}

/// "Use the image on the clipboard": the previous clipboard image becomes the pending image.
#[tauri::command]
fn use_clipboard_image(state: State<AppState>) -> Option<capture::PendingImage> {
    let img = state.pending_clipboard_image.lock_safe().take()?;
    let pending = capture::PendingImage::of(&img);
    *state.pending_image.lock_safe() = Some(img);
    let mut payload = state.pending_capture.lock_safe();
    payload.pending_image = Some(pending);
    payload.clipboard_image = None;
    Some(pending)
}

/// Saves the staged image with an optional note. The stage is cleared on success and kept on
/// failure so the user can try again.
#[tauri::command]
fn save_pending_image(app: AppHandle, state: State<AppState>, note: String, project: Option<i64>) -> CmdResult<SaveResult> {
    let Some(prepared) = state.pending_image.lock_safe().take() else {
        return Err("Nothing to save".into());
    };
    let (source_app, source_title) = {
        let p = state.pending_capture.lock_safe();
        (p.source_app.clone(), p.source_title.clone())
    };
    let meta = image_items::ImageMeta { note, source_app, source_title, project_id: project, ..Default::default() };
    let ai_enabled = state.config.lock_safe().ai_enabled;
    let result = commit_image_in(&state.db.lock_safe(), &images_dir(&state.data_dir), ai_enabled, &prepared, meta, "hotkey");
    match result {
        Ok(saved) => {
            state.pending_capture.lock_safe().pending_image = None;
            after_save(&app, &saved);
            Ok(saved)
        }
        Err(e) => {
            *state.pending_image.lock_safe() = Some(prepared);
            Err(e)
        }
    }
}

/// An image dropped on the bubble, saved at once.
#[tauri::command]
fn save_dropped_image(
    app: AppHandle,
    state: State<AppState>,
    bytes: Vec<u8>,
    html: Option<String>,
    project: Option<i64>,
) -> CmdResult<SaveResult> {
    let source = capture::foreground_source(std::process::id());
    let ai_enabled = state.config.lock_safe().ai_enabled;
    // Decode and scale first; the database lock is held only for the save itself.
    let decision = decide_dropped_image(&state.data_dir, bytes, html.as_deref());
    let saved = save_dropped_image_in(&state.db.lock_safe(), &state.data_dir, ai_enabled, decision, project, source)?;
    remember_drop(&state.last_drop, &saved);
    after_save(&app, &saved);
    Ok(saved)
}

/// Shift+drop of an image: stage it and open the save popup with the preview. HTML with text
/// opens the popup with that text instead (Req 4.4).
#[tauri::command]
fn open_capture_with_image(
    app: AppHandle,
    state: State<AppState>,
    bytes: Vec<u8>,
    html: Option<String>,
    project: Option<i64>,
    has_override: bool,
) {
    let (process, title) = capture::foreground_source(std::process::id());
    let decision = decide_dropped_image(&state.data_dir, bytes, html.as_deref());
    let mut grabbed = capture::Grabbed::default();
    let p = &mut grabbed.payload;
    p.source_app = process;
    p.source_title = title;
    p.project_id = project;
    p.has_project_override = has_override;
    match decision.image {
        None => {
            p.selected = decision.text.text;
            p.plain_text_fallback = decision.text.plain_text_fallback;
        }
        Some(Ok(img)) => {
            p.pending_image = Some(capture::PendingImage::of(&img));
            grabbed.staged_image = Some(img);
        }
        Some(Err(e)) => p.image_error = Some(e.to_string()),
    }
    show_grabbed(&app, grabbed);
}

/// PNG bytes of a stored image. The name is checked before any file is touched, and no path
/// ever crosses IPC (Req 9.11, 9.12).
fn read_image_in(images_dir: &std::path::Path, file_name: &str) -> CmdResult<Vec<u8>> {
    if !images::is_valid_file_name(file_name) {
        return Err("invalid image file name".into());
    }
    images::read_checked(images_dir, file_name).map_err(err)
}

#[tauri::command]
fn get_image(state: State<AppState>, file_name: String) -> CmdResult<Vec<u8>> {
    read_image_in(&images_dir(&state.data_dir), &file_name)
}

/// Remote images are fetched only after the user asks, are capped at 10 MB and are never stored.
const MAX_REMOTE_IMAGE_BYTES: usize = 10_485_760;

fn remote_image_url_ok(url: &str) -> bool {
    sanitize::allowed_image_scheme(url)
        && reqwest::Url::parse(url.trim()).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

/// The image type from the leading bytes. SVG, HTML and anything else is refused.
fn sniff_image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        Some("bmp")
    } else {
        None
    }
}

fn image_data_url(bytes: &[u8]) -> Option<String> {
    use base64::Engine as _;
    let kind = sniff_image_type(bytes)?;
    Some(format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Fetches one remote image for "Load remote images" (Req 9.9) and returns a `data:` URL.
/// Logs only "remote image" and the status class, never the URL.
#[tauri::command]
async fn load_remote_image(app: AppHandle, url: String) -> CmdResult<String> {
    const FAILED: &str = "Couldn't load this image.";
    if !remote_image_url_ok(&url) {
        return Err(FAILED.into());
    }
    let http = app.state::<AppState>().http.clone();
    let mut resp = match http.get(url.trim()).send().await {
        Ok(r) => r,
        Err(_) => {
            debug_log(&app, "remote image: request failed");
            return Err(FAILED.into());
        }
    };
    if !resp.status().is_success() {
        debug_log(&app, &format!("remote image: HTTP {}xx", resp.status().as_u16() / 100));
        return Err(FAILED.into());
    }
    let mut body: Vec<u8> = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > MAX_REMOTE_IMAGE_BYTES {
                    debug_log(&app, "remote image: over the size limit");
                    return Err(FAILED.into());
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => {
                debug_log(&app, "remote image: download failed");
                return Err(FAILED.into());
            }
        }
    }
    image_data_url(&body).ok_or_else(|| {
        debug_log(&app, "remote image: not a supported image type");
        FAILED.to_string()
    })
}

/// Deletes an item and every image file that no other item still uses (Req 4.15). Returns
/// how many file deletions failed; those are logged by count only.
fn delete_item_in(conn: &Connection, images_dir: &std::path::Path, id: i64) -> CmdResult<usize> {
    let files = db::delete_item_with_files(conn, id).map_err(err)?;
    Ok(files.iter().filter(|f| images::delete_checked(images_dir, f).is_err()).count())
}

/// Removes every file in the images folder (Req 4.16). Returns how many could not be removed.
fn wipe_images(images_dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(images_dir) else { return 0 };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| std::fs::remove_file(e.path()).is_err())
        .count()
}

/// Backs up the database, wipes it, then removes every image file (Req 4.16). If the backup
/// fails nothing is deleted. Returns how many image files could not be removed.
fn delete_library_in(conn: &Connection, data_dir: &std::path::Path) -> CmdResult<usize> {
    db::backup_database(conn, &data_dir.join("recallos.db"), "before-delete").map_err(err)?;
    db::delete_library(conn).map_err(err)?;
    Ok(wipe_images(&images_dir(data_dir)))
}

/// Remembers a drop for "Undo last drop". A duplicate is never remembered, so undo can never
/// delete an item that was there before the drop.
fn remember_drop(last_drop: &Mutex<Option<i64>>, saved: &SaveResult) {
    if !saved.duplicate {
        *last_drop.lock_safe() = Some(saved.id);
    }
}

/// Undoes a drop: the item, its capture event and its own image files.
fn undo_drop_in(conn: &Connection, images_dir: &std::path::Path, id: i64) -> CmdResult<usize> {
    let failed = delete_item_in(conn, images_dir, id)?;
    db::delete_capture_event(conn, id).map_err(err)?;
    Ok(failed)
}

fn undo_last_drop(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Some(id) = state.last_drop.lock_safe().take() else { return };
    let failed = undo_drop_in(&state.db.lock_safe(), &images_dir(&state.data_dir), id);
    if let Ok(n @ 1..) = failed {
        debug_log(app, &format!("undo: could not remove {n} image file(s)"));
    }
    let _ = app.emit("items-changed", id);
    let _ = app.emit_to("bubble", "bubble-undone", id);
}

#[tauri::command]
fn open_search_popup(app: AppHandle) {
    open_search(&app);
}

#[tauri::command]
fn bubble_menu(app: AppHandle, window: tauri::Window) -> CmdResult<()> {
    let has_drop = app.state::<AppState>().last_drop.lock_safe().is_some();
    let undo = MenuItem::with_id(&app, "bubble-undo", "Undo last drop", has_drop, None::<&str>).map_err(err)?;
    let search = MenuItem::with_id(&app, "bubble-search", "Search saved items", true, None::<&str>).map_err(err)?;
    let library = MenuItem::with_id(&app, "bubble-library", "Open library", true, None::<&str>).map_err(err)?;
    let hide = MenuItem::with_id(&app, "bubble-hide", "Hide bubble (show it again from the tray)", true, None::<&str>)
        .map_err(err)?;
    let sep = || PredefinedMenuItem::separator(&app).map_err(err);

    // "Drops go into": one checkable entry per project, plus the Inbox.
    let state = app.state::<AppState>();
    let current = state.config.lock_safe().current_project;
    let projects = db::list_projects(&state.db.lock_safe()).map_err(err)?;
    let heading = MenuItem::with_id(&app, "bubble-heading", "Drops go into:", false, None::<&str>).map_err(err)?;
    let mut targets = vec![CheckMenuItem::with_id(
        &app,
        "bubble-project:inbox",
        "Inbox",
        true,
        current.is_none(),
        None::<&str>,
    )
    .map_err(err)?];
    for p in &projects {
        targets.push(
            CheckMenuItem::with_id(
                &app,
                format!("bubble-project:{}", p.id),
                &p.name,
                true,
                current == Some(p.id),
                None::<&str>,
            )
            .map_err(err)?,
        );
    }
    let new_project =
        MenuItem::with_id(&app, "bubble-new-project", "New project…", true, None::<&str>).map_err(err)?;

    let (s1, s2) = (sep()?, sep()?);
    let mut entries: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = vec![&heading];
    entries.extend(targets.iter().map(|t| t as &dyn tauri::menu::IsMenuItem<tauri::Wry>));
    entries.extend([&new_project as &dyn tauri::menu::IsMenuItem<tauri::Wry>, &s1, &undo, &search, &library, &s2, &hide]);
    let menu = Menu::with_items(&app, &entries).map_err(err)?;
    window.popup_menu(&menu).map_err(err)
}

/// Sets where bubble drops (and new captures, by default) are saved. None = Inbox.
fn set_current_project_inner(app: &AppHandle, project: Option<i64>) -> CmdResult<()> {
    let state = app.state::<AppState>();
    if let Some(id) = project {
        if !db::project_exists(&state.db.lock_safe(), id).map_err(err)? {
            return Err("That project no longer exists".into());
        }
    }
    {
        let mut cfg = state.config.lock_safe();
        cfg.current_project = project;
        cfg.save(&state.data_dir).map_err(err)?;
    }
    let _ = app.emit("current-project-changed", project);
    Ok(())
}

fn set_bubble_visible(app: &AppHandle, visible: bool) {
    debug_log(app, &format!("set_bubble_visible({visible})"));
    let state = app.state::<AppState>();
    {
        let mut cfg = state.config.lock_safe();
        cfg.show_bubble = visible;
        let _ = cfg.save(&state.data_dir);
    }
    if let Some(w) = app.get_webview_window("bubble") {
        let _ = if visible { w.show() } else { w.hide() };
    }
    let _ = app.emit("settings-changed", ());
}

/// `project`: None searches everything, 0 the Inbox, otherwise that project.
#[tauri::command]
fn search(
    state: State<AppState>,
    query: String,
    include_imported: bool,
    project: Option<i64>,
    limit: Option<i64>,
) -> CmdResult<Vec<db::SearchHit>> {
    db::search(
        &state.db.lock_safe(),
        &query,
        include_imported,
        db::Scope::from_arg(project),
        limit.unwrap_or(30),
    )
    .map_err(err)
}

/// Notes close in meaning to a question, for the search popup. Empty when search by meaning is
/// off or its model is not ready yet, so the popup then shows word matches only.
#[tauri::command]
async fn search_meaning(
    app: AppHandle,
    query: String,
    project: Option<i64>,
    limit: Option<i64>,
) -> CmdResult<Vec<db::SearchHit>> {
    let (on, embedder) = {
        let state = app.state::<AppState>();
        (state.config.lock_safe().semantic_search, state.embed.embedder())
    };
    let (true, Some(model)) = (on, embedder) else { return Ok(Vec::new()) };
    let words = query.trim().to_string();
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let m = model.clone();
    let vector = tauri::async_runtime::spawn_blocking(move || m.embed_query(&words)).await.map_err(err)??;
    let state = app.state::<AppState>();
    let conn = state.db.lock_safe();
    embed::store::similar_hits(
        &conn,
        model.as_ref(),
        &vector,
        db::Scope::from_arg(project),
        limit.unwrap_or(10).clamp(1, 40) as usize,
    )
    .map_err(err)
}

/// Records that a saved item was actually used: copied, opened, or its source followed.
#[tauri::command]
fn use_item(state: State<AppState>, id: i64, how: String) -> CmdResult<()> {
    use_item_in(&state.db.lock_safe(), &images_dir(&state.data_dir), id, &how, &mut system_clipboard)
}

/// True when the item has an image and no text apart from image references.
fn is_image_only(item: &db::Item) -> bool {
    !item.images.is_empty() && markdown::strip_image_refs(&item.content).trim().is_empty()
}

/// Enter in search, or "Copy text": the raw Markdown as plain text (Req 5.11, 6.6), or the
/// first image as image data for an image-only item (Req 6.7). The retrieval is logged only
/// after the copy succeeded (Req 6.8).
fn use_item_in(
    conn: &Connection,
    images_dir: &std::path::Path,
    id: i64,
    how: &str,
    put: &mut dyn FnMut(ClipOut) -> CmdResult<()>,
) -> CmdResult<()> {
    if how == "copy" {
        let item = db::get_item(conn, id).map_err(err)?.ok_or("Item not found")?;
        if is_image_only(&item) {
            let bytes = images::read_checked(images_dir, &item.images[0].file_name).map_err(err)?;
            let rgba = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                .map_err(|_| "This image could not be read.".to_string())?
                .to_rgba8();
            let (w, h) = rgba.dimensions();
            put(ClipOut::Image { width: w as usize, height: h as usize, rgba: rgba.into_raw() })?;
        } else {
            put(ClipOut::Text(item.content))?;
        }
    }
    db::log_event(conn, "retrieval", Some(id), how).map_err(err)
}

#[tauri::command]
fn log_event(state: State<AppState>, kind: String, item_id: Option<i64>, detail: Option<String>) -> CmdResult<()> {
    const ALLOWED: [&str; 3] = ["search", "miss", "note"];
    if !ALLOWED.contains(&kind.as_str()) {
        return Err(format!("Unknown event kind: {kind}"));
    }
    db::log_event(&state.db.lock_safe(), &kind, item_id, detail.as_deref().unwrap_or("")).map_err(err)
}

/// Markdown block of saved items, ready to paste into any AI chat as background.
fn context_markdown(heading: &str, items: &[db::Item]) -> String {
    let mut md = format!(
        "# {heading}\n\nThese are notes I saved earlier from my own work and past AI \
         chats. Use them as background for what I ask next, and tell me if anything looks outdated or \
         contradicts something else here.\n",
    );
    for it in items {
        let title = if it.title.trim().is_empty() { fallback_title(&it.content) } else { it.title.clone() };
        let date = it.created_at.get(..10).unwrap_or("");
        let mut meta = vec![];
        if !date.is_empty() {
            meta.push(date.to_string());
        }
        if !it.source_app.is_empty() {
            meta.push(format!("from {}", it.source_app));
        }
        md.push_str(&format!("\n## {title}\n_{}_\n\n", meta.join(" · ")));
        if !it.note.trim().is_empty() {
            md.push_str(&format!("**My note:** {}\n\n", it.note.trim()));
        }
        if !it.prompt.trim().is_empty() {
            md.push_str(&format!("**I asked:** {}\n\n", it.prompt.trim()));
        }
        md.push_str(&context_content(it));
        md.push('\n');
    }
    md
}

/// A one-line heading for an item with no title: its first line with text, with Markdown
/// syntax removed so it cannot break the pack's own `##` heading. At most 60 characters.
fn fallback_title(content: &str) -> String {
    let body = markdown::map_image_refs(content, |_, _| Some(String::new()));
    for line in body.lines() {
        let mut l = line.trim();
        if l.starts_with("```") || l.starts_with("~~~") {
            continue;
        }
        l = l.trim_start_matches(['#', '>']).trim_start();
        for bullet in ["- ", "* ", "+ "] {
            l = l.strip_prefix(bullet).unwrap_or(l);
        }
        let mut plain = String::new();
        let mut chars = l.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek().is_some_and(|n| n.is_ascii_punctuation()) => plain.push(chars.next().unwrap()),
                '*' | '`' => {}
                '|' => plain.push(' '),
                _ => plain.push(c),
            }
        }
        // Table delimiter cells such as --- or :---: carry no words.
        let is_delimiter = |w: &str| w.len() >= 3 && w.chars().all(|c| c == '-' || c == ':');
        let text = plain.split_whitespace().filter(|w| !is_delimiter(w)).collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            return text.chars().take(60).collect::<String>().trim_end().to_string();
        }
    }
    "Untitled".into()
}

/// An item's content for Copy for AI: stored images become `[image: <title>]` with no image
/// data (Req 13.6), and content holding a fenced code block is wrapped in a longer fence so
/// the pack's own structure stays intact (Req 13.7).
fn context_content(it: &db::Item) -> String {
    let label = if it.title.trim().is_empty() { "Image" } else { it.title.trim() };
    let body = markdown::map_image_refs(it.content.trim(), |_, target| {
        target.starts_with(image_items::IMAGE_REF_SCHEME).then(|| format!("[image: {label}]"))
    });
    let has_fence = body.lines().any(|l| {
        let t = l.trim_start();
        t.starts_with("```") || t.starts_with("~~~")
    });
    if has_fence {
        let fence = markdown::escape::fence_for(&body, false);
        format!("{fence}markdown\n{body}\n{fence}")
    } else {
        body
    }
}

#[tauri::command]
fn context_pack(state: State<AppState>, ids: Vec<i64>) -> CmdResult<String> {
    context_pack_in(&state.db.lock_safe(), &ids, &mut system_clipboard)
}

/// Builds and copies a context pack. A failed clipboard write returns the error and logs
/// nothing (Req 13.8).
fn context_pack_in(conn: &Connection, ids: &[i64], put: &mut dyn FnMut(ClipOut) -> CmdResult<()>) -> CmdResult<String> {
    let items = db::get_items(conn, ids).map_err(err)?;
    if items.is_empty() {
        return Err("Pick at least one item".into());
    }
    let md = context_markdown("Context from my saved notes", &items);
    put(ClipOut::Text(md.clone()))?;
    let id_list = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    db::log_event(conn, "context_pack", None, &id_list).map_err(err)?;
    Ok(md)
}

// ---------------- Commands: projects ----------------

#[tauri::command]
fn list_projects(state: State<AppState>) -> CmdResult<Vec<db::Project>> {
    db::list_projects(&state.db.lock_safe()).map_err(err)
}

#[tauri::command]
fn create_project(app: AppHandle, state: State<AppState>, name: String) -> CmdResult<db::Project> {
    let p = db::create_project(&state.db.lock_safe(), &name)?;
    let _ = app.emit("projects-changed", ());
    Ok(p)
}

#[tauri::command]
fn rename_project(app: AppHandle, state: State<AppState>, id: i64, name: String) -> CmdResult<()> {
    db::rename_project(&state.db.lock_safe(), id, &name)?;
    let _ = app.emit("projects-changed", ());
    Ok(())
}

#[tauri::command]
fn delete_project(app: AppHandle, state: State<AppState>, id: i64) -> CmdResult<()> {
    db::delete_project(&state.db.lock_safe(), id).map_err(err)?;
    if state.config.lock_safe().current_project == Some(id) {
        set_current_project_inner(&app, None)?;
    }
    let _ = app.emit("projects-changed", ());
    let _ = app.emit("items-changed", 0);
    Ok(())
}

#[tauri::command]
fn set_current_project(app: AppHandle, project: Option<i64>) -> CmdResult<()> {
    set_current_project_inner(&app, project)
}

#[tauri::command]
fn set_item_project(app: AppHandle, state: State<AppState>, id: i64, project: Option<i64>) -> CmdResult<()> {
    {
        let conn = state.db.lock_safe();
        if let Some(pid) = project {
            if !db::project_exists(&conn, pid).map_err(err)? {
                return Err("That project no longer exists".into());
            }
        }
        db::set_item_project(&conn, id, project).map_err(err)?;
    }
    let _ = app.emit("items-changed", id);
    let _ = app.emit("projects-changed", ());
    Ok(())
}

/// Copies everything saved in a project as one block to paste into an AI chat.
#[tauri::command]
fn copy_project(state: State<AppState>, project: i64) -> CmdResult<usize> {
    copy_project_in(&state.db.lock_safe(), project, &mut system_clipboard)
}

/// "Copy for AI" on a project. The event is logged only after the copy succeeded (Req 13.8).
fn copy_project_in(conn: &Connection, project: i64, put: &mut dyn FnMut(ClipOut) -> CmdResult<()>) -> CmdResult<usize> {
    let p = db::get_project(conn, project).map_err(err)?.ok_or("That project no longer exists")?;
    let mut items = db::list_items(conn, &format!("project:{project}"), 500, 0).map_err(err)?;
    if items.is_empty() {
        return Err(format!("Nothing saved in {} yet", p.name));
    }
    items.reverse(); // oldest first reads better as background
    put(ClipOut::Text(context_markdown(&format!("Context: {}", p.name), &items)))?;
    db::log_event(conn, "context_pack", None, &format!("project {}", p.name)).map_err(err)?;
    Ok(items.len())
}

// ---------------- Commands: library ----------------

#[derive(Serialize)]
struct LibraryPage {
    items: Vec<db::Item>,
    counts: db::Counts,
}

#[tauri::command]
fn list_items(state: State<AppState>, view: String, limit: Option<i64>, offset: Option<i64>) -> CmdResult<LibraryPage> {
    let conn = state.db.lock_safe();
    Ok(LibraryPage {
        items: db::list_items(&conn, &view, limit.unwrap_or(200), offset.unwrap_or(0)).map_err(err)?,
        counts: db::counts(&conn).map_err(err)?,
    })
}

#[tauri::command]
fn get_item(state: State<AppState>, id: i64) -> CmdResult<Option<db::Item>> {
    db::get_item(&state.db.lock_safe(), id).map_err(err)
}

#[tauri::command]
fn update_item(app: AppHandle, state: State<AppState>, id: i64, patch: db::ItemPatch) -> CmdResult<()> {
    db::update_item(&state.db.lock_safe(), id, &patch).map_err(err)?;
    let _ = app.emit("items-changed", id);
    Ok(())
}

#[tauri::command]
fn delete_item(app: AppHandle, state: State<AppState>, id: i64) -> CmdResult<()> {
    let failed = delete_item_in(&state.db.lock_safe(), &images_dir(&state.data_dir), id)?;
    if failed > 0 {
        debug_log(&app, &format!("delete: could not remove {failed} image file(s)"));
    }
    // Nothing left to undo if the last dropped item was deleted by hand.
    let mut last = state.last_drop.lock_safe();
    if *last == Some(id) {
        *last = None;
    }
    drop(last);
    let _ = app.emit("items-changed", id);
    Ok(())
}

#[tauri::command]
fn retry_ai(app: AppHandle, state: State<AppState>, id: Option<i64>) -> CmdResult<usize> {
    let n = db::requeue_ai(&state.db.lock_safe(), id).map_err(err)?;
    kick_ai(&app);
    Ok(n)
}

#[tauri::command]
fn open_in_library(app: AppHandle, id: i64) {
    show_window(&app, "main");
    let _ = app.emit_to("main", "library-open-item", id);
}

#[derive(Serialize)]
struct StatsPage {
    weeks: Vec<db::WeekStats>,
    misses: Vec<db::EventRow>,
}

#[tauri::command]
fn stats(state: State<AppState>) -> CmdResult<StatsPage> {
    let conn = state.db.lock_safe();
    Ok(StatsPage {
        weeks: db::weekly_stats(&conn).map_err(err)?,
        misses: db::recent_misses(&conn, 30).map_err(err)?,
    })
}

// ---------------- Commands: import / export ----------------

#[tauri::command]
async fn import_export_file(app: AppHandle, path: String) -> CmdResult<importer::ImportReport> {
    let app2 = app.clone();
    let report = tauri::async_runtime::spawn_blocking(move || -> CmdResult<importer::ImportReport> {
        let v = importer::read_export(std::path::Path::new(&path))?;
        let (format, conversations, msgs) = importer::parse(&v)?;
        let state = app2.state::<AppState>();
        let mut conn = state.db.lock_safe();
        let added = db::insert_imported(&mut conn, &msgs).map_err(err)?;
        db::log_event(&conn, "import", None, &format!("{format}: {added} new of {}", msgs.len())).map_err(err)?;
        Ok(importer::ImportReport { format, conversations, messages: msgs.len(), added })
    })
    .await
    .map_err(err)??;
    let _ = app.emit("items-changed", 0);
    Ok(report)
}

#[tauri::command]
fn export_library(state: State<AppState>, dir: String) -> CmdResult<String> {
    let (items, projects) = {
        let conn = state.db.lock_safe();
        (db::all_captured(&conn).map_err(err)?, db::list_projects(&conn).map_err(err)?)
    };
    let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M%S").to_string();
    let report = export_library_in(&items, &projects, &images_dir(&state.data_dir), &PathBuf::from(dir), &stamp)?;
    // Two paths, then one line per image that could not be copied (Req 13.4).
    let mut out = format!("{}\n{}", report.md_path.display(), report.json_path.display());
    for (id, name) in &report.missing_images {
        out.push_str(&format!("\nImage not copied: item {id}, {name}"));
    }
    Ok(out)
}

#[derive(Debug)]
struct ExportReport {
    md_path: PathBuf,
    json_path: PathBuf,
    /// (item id, file name) of each image that could not be copied. Its reference is left as
    /// it was; every other item and image is still exported.
    missing_images: Vec<(i64, String)>,
}

/// Copies one stored image next to the export as `images/<name>`. A same-named file already
/// there is kept as it is, so an earlier export is never changed.
fn export_image(src_dir: &std::path::Path, dest_images: &std::path::Path, name: &str) -> Result<(), ()> {
    if !images::is_valid_file_name(name) {
        return Err(());
    }
    if dest_images.join(name).is_file() {
        return Ok(());
    }
    let bytes = images::read_checked(src_dir, name).map_err(|_| ())?;
    images::write_atomic(dest_images, name, &bytes).map_err(|_| ())
}

/// Writes the Markdown and JSON export with image files (Req 13.1-13.5).
fn export_library_in(
    items: &[db::Item],
    projects: &[db::Project],
    images_src: &std::path::Path,
    dir: &std::path::Path,
    stamp: &str,
) -> CmdResult<ExportReport> {
    let project_name = |id: Option<i64>| {
        id.and_then(|id| projects.iter().find(|p| p.id == id)).map(|p| p.name.as_str()).unwrap_or("Inbox")
    };
    let dest_images = dir.join("images");
    let mut missing: Vec<(i64, String)> = Vec::new();
    let mut json_items: Vec<serde_json::Value> = Vec::with_capacity(items.len());
    let mut md = format!("# RecallOS export ({stamp})\n\n{} captured items.\n", items.len());
    for it in items {
        // Raw Markdown, unchanged except that stored image references point at the copies.
        let content = markdown::map_image_refs(&it.content, |alt, target| {
            let name = target.strip_prefix(image_items::IMAGE_REF_SCHEME)?;
            match export_image(images_src, &dest_images, name) {
                Ok(()) => Some(format!("![{alt}](images/{name})")),
                Err(()) => {
                    if !missing.iter().any(|(i, n)| *i == it.id && n == name) {
                        missing.push((it.id, name.to_string()));
                    }
                    None
                }
            }
        });
        // Image rows without a reference in the text are still copied and listed.
        for img in &it.images {
            if !missing.iter().any(|(i, n)| *i == it.id && *n == img.file_name)
                && export_image(images_src, &dest_images, &img.file_name).is_err()
            {
                missing.push((it.id, img.file_name.clone()));
            }
        }

        let mut value = serde_json::to_value(it).map_err(err)?;
        if !it.images.is_empty() {
            let files: Vec<serde_json::Value> = it
                .images
                .iter()
                .map(|img| serde_json::json!({ "file_name": img.file_name, "path": format!("images/{}", img.file_name) }))
                .collect();
            value["exported_images"] = serde_json::Value::Array(files);
        }
        json_items.push(value);

        let title = if it.title.is_empty() { "Untitled" } else { &it.title };
        md.push_str(&format!(
            "\n---\n\n## {title}\n\n- Project: {}\n- Saved: {}\n- Source: {} {}\n- Tags: {}\n",
            project_name(it.project_id),
            it.created_at,
            it.source_app,
            it.source_title,
            it.tags
        ));
        if !it.source_url.is_empty() {
            md.push_str(&format!("- Link: {}\n", it.source_url));
        }
        if !it.summary.is_empty() {
            md.push_str(&format!("\n> {}\n", it.summary));
        }
        if !it.note.is_empty() {
            md.push_str(&format!("\n**Note:** {}\n", it.note));
        }
        md.push_str(&format!("\n{content}\n"));
    }
    let json = serde_json::to_string_pretty(&json_items).map_err(err)?;
    let (md_path, json_path) = write_export_files(dir, stamp, &json, &md)?;
    Ok(ExportReport { md_path, json_path, missing_images: missing })
}

/// Writes the Markdown and JSON export into `dir`, creating the folder if needed. Existing files
/// are never overwritten (a numbered name is used instead), and a failed write leaves no
/// half-finished pair behind. Returns (markdown path, json path).
fn write_export_files(dir: &std::path::Path, stamp: &str, json: &str, md: &str) -> CmdResult<(PathBuf, PathBuf)> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create the export folder {}: {e}", dir.display()))?;
    let write_new = |path: &PathBuf, text: &str| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    for n in 1..=99 {
        let suffix = if n == 1 { String::new() } else { format!("-{n}") };
        let json_path = dir.join(format!("recallos-export-{stamp}{suffix}.json"));
        let md_path = dir.join(format!("recallos-export-{stamp}{suffix}.md"));
        if json_path.exists() || md_path.exists() {
            continue;
        }
        write_new(&json_path, json).map_err(|e| format!("Could not write {}: {e}", json_path.display()))?;
        if let Err(e) = write_new(&md_path, md) {
            let _ = std::fs::remove_file(&json_path);
            let _ = std::fs::remove_file(&md_path);
            return Err(format!("Could not write {}: {e}", md_path.display()));
        }
        return Ok((md_path, json_path));
    }
    Err("Too many exports with the same timestamp in that folder".into())
}

/// Deletes every saved item, project and stat. A backup copy of the database is made first and
/// kept in the data folder. Settings and the saved API key are not touched.
#[tauri::command]
fn delete_library(app: AppHandle, state: State<AppState>) -> CmdResult<()> {
    let failed = delete_library_in(&state.db.lock_safe(), &state.data_dir)?;
    if failed > 0 {
        debug_log(&app, &format!("delete library: could not remove {failed} image file(s)"));
    }
    *state.last_drop.lock_safe() = None;
    *state.pending_capture.lock_safe() = Default::default();
    *state.pending_image.lock_safe() = None;
    *state.pending_clipboard_image.lock_safe() = None;
    {
        let mut cfg = state.config.lock_safe();
        if cfg.current_project.is_some() {
            cfg.current_project = None;
            let _ = cfg.save(&state.data_dir);
        }
    }
    debug_log(&app, "library deleted by the user");
    let _ = app.emit("items-changed", 0);
    let _ = app.emit("projects-changed", ());
    let _ = app.emit("current-project-changed", Option::<i64>::None);
    Ok(())
}

// ---------------- Commands: settings ----------------

fn public_config(state: &AppState) -> PublicConfig {
    let mut c = PublicConfig::from(
        &state.config.lock_safe(),
        &state.data_dir,
        state.hotkey_errors.lock_safe().clone(),
    );
    c.mcp_bridge_path = mcp::app::bridge_path();
    c.mcp_error = state.mcp_error.lock_safe().clone();
    c
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> PublicConfig {
    public_config(&state)
}

/// Progress of search by meaning, for Settings.
#[tauri::command]
fn embed_status(state: State<AppState>) -> embed::app::EmbedStatus {
    embed::app::status(&state)
}

/// "Try again" after search by meaning failed to start.
#[tauri::command]
fn embed_retry(app: AppHandle, state: State<AppState>) -> embed::app::EmbedStatus {
    embed::app::apply(&app, true);
    embed::app::status(&state)
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<AppState>, update: SettingsUpdate) -> CmdResult<PublicConfig> {
    let mut next = state.config.lock_safe().clone();
    if let Some(v) = update.ai_enabled {
        next.ai_enabled = v;
        if v {
            // The notice sits next to this toggle, so turning it on counts as having read it.
            next.ai_notice_seen = true;
        }
    }
    if let Some(v) = update.ai_notice_seen {
        next.ai_notice_seen = v;
    }
    if let Some(v) = update.model.filter(|m| !m.trim().is_empty()) {
        next.model = v.trim().to_string();
    }
    let hotkeys_requested = update.capture_hotkey.is_some() || update.search_hotkey.is_some();
    if let Some(v) = update.capture_hotkey {
        next.capture_hotkey = v.trim().to_lowercase();
    }
    if let Some(v) = update.search_hotkey {
        next.search_hotkey = v.trim().to_lowercase();
    }
    let old = state.config.lock_safe().clone();
    let hotkeys_changed = should_apply_hotkeys(
        hotkeys_requested,
        next.capture_hotkey != old.capture_hotkey || next.search_hotkey != old.search_hotkey,
        !state.hotkey_errors.lock_safe().is_empty(),
    );
    if hotkeys_changed {
        let errors = apply_hotkeys(&app, &next);
        if !errors.is_empty() {
            apply_hotkeys(&app, &old);
            return Err(errors.join("\n"));
        }
    }
    if let Some(v) = update.show_bubble {
        next.show_bubble = v;
        if let Some(w) = app.get_webview_window("bubble") {
            let _ = if v { w.show() } else { w.hide() };
        }
    }
    if let Some(v) = update.mcp_access {
        next.mcp_access = v;
    }
    if let Some(v) = update.semantic_search {
        next.semantic_search = v;
    }
    // Last, so a failed hotkey change above leaves the stored key untouched.
    if let Some(v) = update.api_key {
        secrets::set_key(&mut next, &*state.secrets, &v)?;
    }
    next.save(&state.data_dir).map_err(err)?;
    let semantic_changed = next.semantic_search != old.semantic_search;
    *state.config.lock_safe() = next;
    kick_ai(&app);
    mcp::app::apply(&app);
    embed::app::apply(&app, semantic_changed);
    let _ = app.emit("settings-changed", ());
    Ok(public_config(&state))
}

/// Hotkeys are re-registered only when the request carries hotkeys and either they differ
/// from the saved ones or the user is retrying after a failure. A request about anything else
/// (API key, AI toggle, bubble) must never be blocked by a hotkey that failed earlier.
fn should_apply_hotkeys(requested: bool, changed: bool, had_errors: bool) -> bool {
    requested && (changed || had_errors)
}

// ---------------- App setup ----------------

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let cfg = app.state::<AppState>().config.lock_safe().clone();
    let capture_i = MenuItem::with_id(app, "capture", format!("Capture  ({})", cfg.capture_hotkey), true, None::<&str>)?;
    let search_i = MenuItem::with_id(app, "search", format!("Search  ({})", cfg.search_hotkey), true, None::<&str>)?;
    let library_i = MenuItem::with_id(app, "library", "Open library", true, None::<&str>)?;
    let bubble_i = MenuItem::with_id(app, "toggle-bubble", "Show / hide floating bubble", true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", "Quit RecallOS", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&capture_i, &search_i, &library_i, &bubble_i, &sep, &quit_i])?;
    let icon = app
        .default_window_icon()
        .ok_or_else(|| tauri::Error::AssetNotFound("default window icon".into()))?
        .clone();
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip("RecallOS")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id.as_ref() {
            "capture" => {
                // From the tray there's no selection to copy; open with the clipboard as fallback,
                // converted and with its image, like a hotkey capture with nothing selected.
                let app = app.clone();
                std::thread::spawn(move || show_grabbed(&app, capture::clipboard_offer()));
            }
            "search" => open_search(app),
            "library" => {
                show_window(app, "main");
                ensure_bubble(app, "tray library");
            }
            "toggle-bubble" => {
                let visible = app.state::<AppState>().config.lock_safe().show_bubble;
                set_bubble_visible(app, !visible);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_window(tray.app_handle(), "main");
                ensure_bubble(tray.app_handle(), "tray click");
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    util::install_panic_hook();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            debug_log(app, "second launch redirected to this instance");
            show_window(app, "main");
            ensure_bubble(app, "relaunch");
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            util::set_log_dir(&data_dir);
            let conn = match db::open(&data_dir.join("recallos.db")) {
                Ok(c) => c,
                Err(e) => {
                    // Nothing has been changed or recreated: the user's file is left as it is.
                    util::append_log(&data_dir, &format!("startup: cannot open database: {e}"));
                    util::fatal_box(
                        "RecallOS cannot start",
                        &format!(
                            "The library database could not be opened.\n\n{e}\n\nYour data was not changed. \
                             It is in:\n{}\n\nClose any other copy of RecallOS and start it again. \
                             Details are in debug.log in that folder.",
                            data_dir.display()
                        ),
                    );
                    return Err(e.into());
                }
            };
            let (mut config, config_note) = Config::load_checked(&data_dir);
            if let Some(note) = config_note {
                util::append_log(&data_dir, &format!("startup: {note}"));
            }
            let secret_store = secrets::KeyringStore;
            if let Some(note) = secrets::load_and_migrate(&mut config, &secret_store, &data_dir) {
                util::append_log(&data_dir, &format!("startup: {note}"));
            }
            app.manage(AppState {
                db: Mutex::new(conn),
                config: Mutex::new(config.clone()),
                data_dir,
                pending_capture: Mutex::new(Default::default()),
                ai_gate: util::WorkerGate::default(),
                secrets: Box::new(secret_store),
                http: reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(120))
                    .build()?,
                hotkey_errors: Mutex::new(Vec::new()),
                last_drop: Mutex::new(None),
                pending_image: Mutex::new(None),
                pending_clipboard_image: Mutex::new(None),
                mcp: Mutex::new(None),
                mcp_error: Mutex::new(None),
                embed: embed::app::EmbedState::new(),
            });
            // Windows are declared with "create": false so they only load once the database
            // and settings above exist; otherwise their first commands can fail at startup.
            let start_hidden = std::env::args().any(|a| a == "--hidden");
            for mut window in app.config().app.windows.clone() {
                if start_hidden && window.label == "main" {
                    window.visible = false; // started with Windows: stay in the tray
                }
                tauri::WebviewWindowBuilder::from_config(app.handle(), &window)?.build()?;
            }
            // Right-click menu of the floating bubble.
            app.on_menu_event(|app, ev| match ev.id().as_ref() {
                "bubble-undo" => undo_last_drop(app),
                "bubble-search" => open_search(app),
                "bubble-library" => show_window(app, "main"),
                "bubble-hide" => set_bubble_visible(app, false),
                "bubble-new-project" => {
                    show_window(app, "main");
                    let _ = app.emit_to("main", "library-new-project", ());
                }
                id => {
                    if let Some(target) = id.strip_prefix("bubble-project:") {
                        let project = if target == "inbox" { None } else { target.parse().ok() };
                        let _ = set_current_project_inner(app, project);
                    }
                }
            });
            let handle = app.handle().clone();
            if !apply_hotkeys(&handle, &config).is_empty() {
                // Another app may hold the key briefly at login; try once more shortly after.
                let h = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    let cfg = h.state::<AppState>().config.lock_safe().clone();
                    apply_hotkeys(&h, &cfg);
                });
            }
            debug_log(&handle, &format!("startup: show_bubble={} hidden={start_hidden}", config.show_bubble));
            // The bubble normally shows itself after placing itself on screen (a JS round-trip);
            // back that up from here in case it never lands.
            let h = handle.clone();
            std::thread::spawn(move || {
                for secs in [2, 3, 5] {
                    std::thread::sleep(std::time::Duration::from_secs(secs));
                    ensure_bubble(&h, "startup check");
                }
            });
            build_tray(&handle)?;
            kick_ai(&handle);
            mcp::app::apply(&handle);
            embed::app::apply(&handle, true);
            // Any change to the library wakes the indexer (it does nothing while the setting is off).
            let h = handle.clone();
            handle.listen("items-changed", move |_| embed::app::kick(&h));
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing any window hides it; the app keeps running in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                debug_log(window.app_handle(), &format!("close requested on '{}' -> hiding", window.label()));
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_pending_capture,
            save_capture,
            search,
            use_item,
            log_event,
            context_pack,
            list_items,
            get_item,
            update_item,
            history::list_versions,
            history::restore_version,
            delete_item,
            retry_ai,
            open_in_library,
            stats,
            import_export_file,
            export_library,
            get_settings,
            mcp::grants::pair_connection,
            mcp::grants::list_connections,
            mcp::grants::revoke_connection,
            save_settings,
            save_dropped,
            open_capture_with,
            get_image,
            load_remote_image,
            get_pending_image,
            use_clipboard_image,
            save_pending_image,
            save_dropped_image,
            open_capture_with_image,
            open_search_popup,
            bubble_menu,
            log_debug,
            list_projects,
            create_project,
            rename_project,
            delete_project,
            set_current_project,
            set_item_project,
            copy_project,
            delete_library,
            embed_status,
            embed_retry,
            search_meaning,
        ])
        .run(tauri::generate_context!())
        .expect("error while running RecallOS");
}

#[cfg(test)]
mod tests {
    use super::{should_apply_hotkeys, write_export_files};

    #[test]
    fn export_creates_the_folder_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("recallos-exp-{}", std::process::id())).join("new").join("deeper");
        let (md1, js1) = write_export_files(&dir, "2026-12-09-100000", "[1]", "# one").unwrap();
        let (md2, js2) = write_export_files(&dir, "2026-12-09-100000", "[2]", "# two").unwrap();
        assert_ne!(md1, md2);
        assert_eq!(std::fs::read_to_string(&js1).unwrap(), "[1]", "first export untouched");
        assert_eq!(std::fs::read_to_string(&md2).unwrap(), "# two");
        assert!(js2.to_string_lossy().ends_with("-2.json"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn export_into_an_impossible_folder_fails_with_a_clear_message() {
        // A path below an existing file cannot be created as a folder.
        let file = std::env::temp_dir().join(format!("recallos-exp-file-{}", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let e = write_export_files(&file.join("sub"), "s", "[]", "").unwrap_err();
        assert!(e.contains("Could not create the export folder"), "{e}");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn other_settings_are_not_blocked_by_a_failed_hotkey() {
        // Saving the API key while a hotkey is failing: hotkeys stay untouched.
        assert!(!should_apply_hotkeys(false, false, true));
        assert!(!should_apply_hotkeys(false, false, false));
    }

    #[test]
    fn ai_worker_never_runs_when_tagging_is_off_or_has_no_key() {
        use super::ai_key_if_enabled;
        assert_eq!(ai_key_if_enabled(false, Some("sk-ant-x".into())), None, "off: no request");
        assert_eq!(ai_key_if_enabled(true, None), None);
        assert_eq!(ai_key_if_enabled(true, Some("  ".into())), None);
        assert_eq!(ai_key_if_enabled(true, Some("sk-ant-x".into())).as_deref(), Some("sk-ant-x"));
    }

    #[test]
    fn hotkeys_apply_when_changed_or_retried() {
        assert!(should_apply_hotkeys(true, true, false));
        assert!(should_apply_hotkeys(true, false, true), "Save hotkeys retries a failed registration");
        assert!(!should_apply_hotkeys(true, false, false), "unchanged and healthy: nothing to do");
    }
}