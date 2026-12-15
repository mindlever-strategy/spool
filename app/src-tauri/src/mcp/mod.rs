//! A Model Context Protocol server inside the app. AI apps that speak MCP (Claude Desktop,
//! Claude Code) reach it through `recallos-mcp.exe`, a small bridge that relays stdio to a
//! per-user named pipe. The tools run here, against the same library, the same duplicate
//! check and the same AI worker as the bubble and the hotkeys.

#[cfg(windows)]
pub mod app;
pub mod grants;
#[cfg(windows)]
pub mod pipe;
pub mod protocol;
#[cfg(test)]
pub(crate) mod tests;
pub mod tools;
#[cfg(windows)]
pub mod winsec;

use crate::config::McpAccess;
use crate::embed::TextEmbedder;
use rusqlite::Connection;
use std::sync::{Arc, MutexGuard};

/// What the tools need from the running app. The app implements it over `AppState`; tests
/// implement it over a temporary database.
pub trait Host: Send + Sync {
    /// What AI apps may do right now. Read on every request, so a change in Settings applies at once.
    fn access(&self) -> McpAccess;
    fn ai_enabled(&self) -> bool;
    fn needs_pairing(&self) -> bool {
        true
    }
    fn approve(&self, client: &str, action: &str, details: &str) -> bool;
    fn db(&self) -> MutexGuard<'_, Connection>;
    /// A memory was saved or edited: refresh open windows, and wake the AI worker for a new one.
    fn changed(&self, id: i64, new_item: bool);
    fn embedder(&self) -> Option<Arc<dyn TextEmbedder>> {
        None
    }
    /// Search by meaning is turned on (whether or not the model is ready yet).
    fn semantic_wanted(&self) -> bool {
        false
    }
}
