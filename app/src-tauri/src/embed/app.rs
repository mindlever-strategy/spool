//! Connects search by meaning to the running app: turning it on downloads and loads the model,
//! a background worker keeps the vectors of captured notes up to date, and Settings reads the
//! progress.

use super::{model, store, TextEmbedder};
use crate::util::{LockExt, WorkerGate};
use crate::AppState;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager};

/// Notes embedded per round. Small, so a note saved meanwhile is picked up quickly.
const BATCH: i64 = 4;

#[derive(Debug, Clone, Default)]
struct Phase {
    /// "off", "downloading", "starting", "on" or "error".
    name: &'static str,
    bytes_done: u64,
    error: Option<String>,
}

pub struct EmbedState {
    embedder: Mutex<Option<Arc<dyn TextEmbedder>>>,
    phase: Mutex<Phase>,
    gate: WorkerGate,
    /// Raised whenever the setting changes, so a setup that is still running knows it is stale.
    epoch: AtomicU64,
}

impl EmbedState {
    pub fn new() -> Self {
        Self {
            embedder: Mutex::new(None),
            phase: Mutex::new(Phase { name: "off", ..Phase::default() }),
            gate: WorkerGate::default(),
            epoch: AtomicU64::new(0),
        }
    }

    /// The loaded model, once it is ready to use.
    pub fn embedder(&self) -> Option<Arc<dyn TextEmbedder>> {
        self.embedder.lock_safe().clone()
    }
}

/// What Settings shows.
#[derive(Debug, Serialize)]
pub struct EmbedStatus {
    /// "off", "downloading", "starting", "indexing", "ready" or "error".
    pub phase: &'static str,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub notes_done: i64,
    pub notes_total: i64,
    pub error: Option<String>,
}

pub fn status(state: &AppState) -> EmbedStatus {
    let p = state.embed.phase.lock_safe().clone();
    let mut out = EmbedStatus {
        phase: p.name,
        bytes_done: p.bytes_done,
        bytes_total: model::total_bytes(),
        notes_done: 0,
        notes_total: 0,
        error: p.error,
    };
    if p.name == "on" {
        let id = state.embed.embedder().map(|e| e.model_id().to_string());
        if let Some(id) = id {
            if let Ok((done, total)) = store::progress(&state.db.lock_safe(), &id) {
                out.notes_done = done;
                out.notes_total = total;
                out.phase = if done < total { "indexing" } else { "ready" };
            }
        }
    }
    out
}

fn set_phase(state: &AppState, epoch: u64, f: impl FnOnce(&mut Phase)) -> bool {
    if state.embed.epoch.load(Ordering::SeqCst) != epoch {
        return false;
    }
    f(&mut state.embed.phase.lock_safe());
    true
}

/// Makes the model match the saved setting. `restart_failed` also retries after an error (at
/// launch, when the setting was just turned on, or from "Try again"); other saves leave a
/// failed download alone instead of silently going online again.
pub fn apply(app: &AppHandle, restart_failed: bool) {
    let state = app.state::<AppState>();
    let want = state.config.lock_safe().semantic_search;
    let current = state.embed.phase.lock_safe().name;
    if want {
        let busy = matches!(current, "downloading" | "starting" | "on");
        if busy || (current == "error" && !restart_failed) {
            return;
        }
        let epoch = state.embed.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        *state.embed.phase.lock_safe() = Phase { name: "downloading", ..Phase::default() };
        let app = app.clone();
        tauri::async_runtime::spawn(async move { setup(app, epoch).await });
    } else {
        state.embed.epoch.fetch_add(1, Ordering::SeqCst);
        *state.embed.embedder.lock_safe() = None;
        *state.embed.phase.lock_safe() = Phase { name: "off", ..Phase::default() };
        // Turning it off removes the index and the model: nothing is left behind.
        let _ = store::forget_all(&state.db.lock_safe());
        let _ = std::fs::remove_dir_all(model::models_root(&state.data_dir));
    }
}

async fn setup(app: AppHandle, epoch: u64) {
    let state = app.state::<AppState>();
    let dir = model::model_dir(&state.data_dir);
    let loaded: Result<model::OnnxEmbedder, String> = async {
        if !model::is_downloaded(&dir) {
            let handle = app.clone();
            model::download(&dir, move |done, _| {
                let st = handle.state::<AppState>();
                set_phase(&st, epoch, |p| p.bytes_done = done);
            })
            .await?;
        }
        set_phase(&state, epoch, |p| p.name = "starting");
        let d = dir.clone();
        tauri::async_runtime::spawn_blocking(move || model::OnnxEmbedder::load(&d))
            .await
            .map_err(|e| format!("The search model could not start: {e}"))?
    }
    .await;
    if state.embed.epoch.load(Ordering::SeqCst) != epoch {
        return; // turned off, or restarted, while this was running
    }
    match loaded {
        Ok(m) => {
            *state.embed.embedder.lock_safe() = Some(Arc::new(m));
            set_phase(&state, epoch, |p| p.name = "on");
            crate::debug_log(&app, "embed: search by meaning is ready");
            kick(&app);
        }
        Err(e) => {
            // A file that failed its checksum must not stay: the next try downloads it again.
            // Files that are fine stay, so a machine that cannot run the model does not
            // download 36 MB on every try.
            model::discard_bad_files(&dir);
            crate::debug_log(&app, &format!("embed: could not start: {e}"));
            set_phase(&state, epoch, |p| {
                p.name = "error";
                p.error = Some(e);
            });
        }
    }
}

fn fail(app: &AppHandle, message: String) {
    let state = app.state::<AppState>();
    crate::debug_log(app, &format!("embed: stopped: {message}"));
    *state.embed.embedder.lock_safe() = None;
    *state.embed.phase.lock_safe() = Phase { name: "error", bytes_done: 0, error: Some(message) };
}

fn work_waiting(state: &AppState) -> bool {
    let Some(e) = state.embed.embedder() else { return false };
    store::pending(&state.db.lock_safe(), e.model_id(), 1).map(|p| !p.is_empty()).unwrap_or(false)
}

/// Embeds captured notes that have no up-to-date vectors. Safe to call repeatedly; one worker.
pub fn kick(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.embed.embedder().is_none() || !state.embed.gate.try_start() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        loop {
            loop {
                let Some(emb) = state.embed.embedder() else { break };
                let model_id = emb.model_id().to_string();
                let batch = match store::pending(&state.db.lock_safe(), &model_id, BATCH) {
                    Ok(b) => b,
                    Err(e) => {
                        fail(&app, format!("could not read the library: {e}"));
                        state.embed.gate.finish(|| false);
                        return;
                    }
                };
                if batch.is_empty() {
                    break;
                }
                let work = batch.clone();
                let worker = emb.clone();
                let made = tauri::async_runtime::spawn_blocking(move || {
                    work.iter().map(|p| worker.embed_passages(&p.passages)).collect::<Result<Vec<_>, String>>()
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                let vectors = match made {
                    Ok(v) => v,
                    Err(e) => {
                        fail(&app, e);
                        state.embed.gate.finish(|| false);
                        return;
                    }
                };
                let mut conn = state.db.lock_safe();
                for (p, v) in batch.iter().zip(vectors) {
                    if let Err(e) = store::store(&mut conn, p, &model_id, &v) {
                        drop(conn);
                        fail(&app, format!("could not save vectors: {e}"));
                        state.embed.gate.finish(|| false);
                        return;
                    }
                }
            }
            if !state.embed.gate.finish(|| work_waiting(&state)) {
                break;
            }
        }
    });
}
