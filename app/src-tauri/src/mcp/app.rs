//! Connects the MCP tools to the running app: its library, its settings, its windows and its
//! AI worker. Also starts and stops the pipe when the access setting changes.

use super::Host;
use crate::AppState;
use crate::config::McpAccess;
use crate::util::LockExt;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Arc, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};

pub struct AppHost(pub AppHandle);

impl Host for AppHost {
    fn access(&self) -> McpAccess {
        self.0.state::<AppState>().inner().config.lock_safe().mcp_access
    }

    fn ai_enabled(&self) -> bool {
        self.0.state::<AppState>().inner().config.lock_safe().ai_enabled
    }

    fn approve(&self, client: &str, action: &str, details: &str) -> bool {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
        self.0
            .dialog()
            .message(format!(
                "{client} requests {action}.\n\nProposed fields (untrusted data)\n{details}"
            ))
            .title("RecallOS • Review memory change")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Approve change".into(),
                "Cancel".into(),
            ))
            .blocking_show()
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.state::<AppState>().inner().db.lock_safe()
    }

    fn changed(&self, id: i64, new_item: bool) {
        let _ = self.0.emit("items-changed", id);
        if new_item {
            crate::kick_ai(&self.0);
        }
    }

    fn embedder(&self) -> Option<Arc<dyn crate::embed::TextEmbedder>> {
        let state = self.0.state::<AppState>();
        if !state.inner().config.lock_safe().semantic_search {
            return None;
        }
        state.inner().embed.embedder()
    }

    fn semantic_wanted(&self) -> bool {
        self.0.state::<AppState>().inner().config.lock_safe().semantic_search
    }
}

/// Starts or stops the pipe so it matches the saved access setting. Safe to call at any time.
pub fn apply(app: &AppHandle) {
    let state = app.state::<AppState>();
    let wanted = state.inner().config.lock_safe().mcp_access.is_on();
    let mut running = state.inner().mcp.lock_safe();
    if wanted && running.is_none() {
        let started =
            super::winsec::pipe_name().and_then(|name| super::pipe::start(Arc::new(AppHost(app.clone())), &name));
        match started {
            Ok(server) => {
                *running = Some(server);
                *state.inner().mcp_error.lock_safe() = None;
                crate::debug_log(app, "mcp: server started");
            }
            Err(e) => {
                crate::debug_log(app, &format!("mcp: could not start: {e}"));
                *state.inner().mcp_error.lock_safe() = Some(e);
            }
        }
    } else if !wanted {
        let server = running.take();
        *state.inner().mcp_error.lock_safe() = None;
        drop(running);
        if let Some(s) = server {
            s.stop();
            crate::debug_log(app, "mcp: server stopped");
        }
    }
}

/// `recallos-mcp.exe` next to the app, when it is there (an installed app; a dev build has it
/// only after `cargo build --bins`).
pub fn bridge_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let bridge = exe.parent()?.join("recallos-mcp.exe");
    bridge.is_file().then(|| bridge.display().to_string())
}
