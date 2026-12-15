//! Settings stored as JSON in the app's config folder.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

/// What AI apps may do through the local MCP server. Off means the server does not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAccess {
    #[default]
    Off,
    /// Search and read memories only.
    ReadOnly,
    /// Also request approved saves and edits.
    ReadWrite,
}

impl McpAccess {
    pub fn allows_write(self) -> bool {
        self == McpAccess::ReadWrite
    }
    pub fn is_on(self) -> bool {
        self != McpAccess::Off
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Turns the background AI pass (title, summary, kind, tags) on or off.
    pub ai_enabled: bool,
    /// The user has seen that AI tagging sends capture text to Anthropic.
    pub ai_notice_seen: bool,
    /// Claude model used for the AI pass.
    pub model: String,
    /// API key. Leave empty to use the ANTHROPIC_API_KEY environment variable instead.
    /// Only used by old installs, and when Windows Credential Manager refused the key during
    /// migration. New keys live in the credential store (`stored_key`), never in this file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    /// The key read from Windows Credential Manager. Held in memory only.
    #[serde(skip)]
    pub stored_key: String,
    pub capture_hotkey: String,
    pub search_hotkey: String,
    /// Show the always-on-top bubble you can drop text onto.
    pub show_bubble: bool,
    /// Project that bubble drops and new captures go into. None = Inbox.
    pub current_project: Option<i64>,
    /// What AI apps may do through the local MCP server.
    pub mcp_access: McpAccess,
    /// Search by meaning: a small model is downloaded once and runs on this PC. Off by default.
    pub semantic_search: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            // Off until the user turns it on: nothing is sent to Anthropic by default.
            ai_enabled: false,
            ai_notice_seen: false,
            model: DEFAULT_MODEL.into(),
            api_key: String::new(),
            stored_key: String::new(),
            // Ctrl+Alt+S is taken by another app on the dev machine; K = "keep".
            capture_hotkey: "ctrl+alt+k".into(),
            search_hotkey: "ctrl+alt+f".into(),
            show_bubble: true,
            current_project: None,
            // Off until the user turns it on: no AI app can reach the library by default.
            mcp_access: McpAccess::Off,
            // Off until the user turns it on: nothing is downloaded by default.
            semantic_search: false,
        }
    }
}

impl Config {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("config.json")
    }

    /// Reads settings. A missing file gives the defaults. A file that cannot be read or parsed
    /// is renamed to `config.json.bad-<timestamp>` (so the next save cannot overwrite it) and
    /// the defaults are used. The returned note says what happened, for the log.
    pub fn load_checked(dir: &Path) -> (Self, Option<String>) {
        let path = Self::path(dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => return (Self::default(), Some(format!("config.json could not be read ({e}); using defaults"))),
        };
        match serde_json::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                cfg.sanitize();
                (cfg, None)
            }
            Err(e) => {
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let bad = dir.join(format!("config.json.bad-{stamp}"));
                let kept = match std::fs::rename(&path, &bad) {
                    Ok(()) => format!("kept as {}", bad.display()),
                    Err(re) => format!("could not be moved aside ({re})"),
                };
                // Only the position: serde's message can quote the offending value, which may be the key.
                let at = format!("line {}, column {}", e.line(), e.column());
                (Self::default(), Some(format!("config.json is not valid ({at}); {kept}; using defaults")))
            }
        }
    }

    /// Replaces values that would break the app (blank model or hotkeys) with the defaults.
    fn sanitize(&mut self) {
        let d = Config::default();
        if self.model.trim().is_empty() {
            self.model = d.model;
        }
        if self.capture_hotkey.trim().is_empty() {
            self.capture_hotkey = d.capture_hotkey;
        }
        if self.search_hotkey.trim().is_empty() {
            self.search_hotkey = d.search_hotkey;
        }
    }

    /// Writes to a temporary file in the same folder, flushes it to disk, then renames it
    /// over `config.json`. A crash in the middle leaves the previous file intact.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("config.json.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, Self::path(dir)).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    /// True when a key saved by the user exists, in the credential store or the old file field.
    pub fn has_saved_key(&self) -> bool {
        !self.stored_key.trim().is_empty() || !self.api_key.trim().is_empty()
    }

    /// The key to call Claude with: the saved key, else ANTHROPIC_API_KEY.
    pub fn effective_key(&self) -> Option<String> {
        for k in [&self.stored_key, &self.api_key] {
            if !k.trim().is_empty() {
                return Some(k.trim().to_string());
            }
        }
        std::env::var("ANTHROPIC_API_KEY").ok().filter(|k| !k.trim().is_empty())
    }
}

/// What the settings screen sees: never the key itself.
#[derive(Debug, Serialize)]
pub struct PublicConfig {
    pub ai_enabled: bool,
    pub ai_notice_seen: bool,
    pub model: String,
    pub key_source: &'static str,
    pub capture_hotkey: String,
    pub search_hotkey: String,
    pub data_dir: String,
    pub hotkey_errors: Vec<String>,
    pub show_bubble: bool,
    pub current_project: Option<i64>,
    pub mcp_access: McpAccess,
    /// Full path of `recallos-mcp.exe` when it sits next to the app, else None (a dev build).
    pub mcp_bridge_path: Option<String>,
    /// Why the MCP server could not start, when access is on but it is not running.
    pub mcp_error: Option<String>,
    pub semantic_search: bool,
}

impl PublicConfig {
    pub fn from(c: &Config, data_dir: &Path, hotkey_errors: Vec<String>) -> Self {
        let key_source = if c.has_saved_key() {
            "saved"
        } else if std::env::var("ANTHROPIC_API_KEY").map(|k| !k.trim().is_empty()).unwrap_or(false) {
            "env"
        } else {
            "none"
        };
        Self {
            ai_enabled: c.ai_enabled,
            ai_notice_seen: c.ai_notice_seen,
            model: c.model.clone(),
            key_source,
            capture_hotkey: c.capture_hotkey.clone(),
            search_hotkey: c.search_hotkey.clone(),
            data_dir: data_dir.display().to_string(),
            hotkey_errors,
            show_bubble: c.show_bubble,
            current_project: c.current_project,
            mcp_access: c.mcp_access,
            mcp_bridge_path: None,
            mcp_error: None,
            semantic_search: c.semantic_search,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct SettingsUpdate {
    pub ai_enabled: Option<bool>,
    pub ai_notice_seen: Option<bool>,
    pub model: Option<String>,
    /// Some("") clears the saved key; None leaves it unchanged.
    pub api_key: Option<String>,
    pub capture_hotkey: Option<String>,
    pub search_hotkey: Option<String>,
    pub show_bubble: Option<bool>,
    pub mcp_access: Option<McpAccess>,
    pub semantic_search: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("recallos-cfg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn save_then_load_roundtrip_leaves_no_temp_file() {
        let d = temp_dir("roundtrip");
        let mut c = Config::default();
        c.model = "claude-haiku-5-5".into();
        c.current_project = Some(7);
        c.save(&d).unwrap();
        assert!(!d.join("config.json.tmp").exists());
        let (loaded, note) = Config::load_checked(&d);
        assert!(note.is_none());
        assert_eq!((loaded.model.as_str(), loaded.current_project), ("claude-haiku-5-5", Some(7)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_file_is_kept_aside_not_overwritten() {
        let d = temp_dir("corrupt");
        std::fs::write(Config::path(&d), "{ \"api_key\": \"sk-keep-me\", \"model\": ").unwrap();
        let (cfg, note) = Config::load_checked(&d);
        assert_eq!(cfg.model, DEFAULT_MODEL);
        let note = note.unwrap();
        assert!(note.contains("config.json.bad-"));
        assert!(!note.contains("sk-keep-me"), "the log note must not quote file contents");
        assert!(!Config::path(&d).exists(), "bad file moved away");
        let kept: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("config.json.bad-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert!(std::fs::read_to_string(kept[0].path()).unwrap().contains("sk-keep-me"));
        // Saving afterwards must not touch the kept copy.
        cfg.save(&d).unwrap();
        assert!(std::fs::read_to_string(kept[0].path()).unwrap().contains("sk-keep-me"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_file_gives_defaults_without_a_note() {
        let d = temp_dir("missing");
        let (cfg, note) = Config::load_checked(&d);
        assert!(note.is_none());
        assert_eq!(cfg.capture_hotkey, "ctrl+alt+k");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated_and_blanks_replaced() {
        let d = temp_dir("fields");
        std::fs::write(Config::path(&d), r#"{"future_option": true, "model": "  ", "capture_hotkey": ""}"#).unwrap();
        let (cfg, note) = Config::load_checked(&d);
        assert!(note.is_none());
        assert_eq!(cfg.model, DEFAULT_MODEL);
        assert_eq!(cfg.capture_hotkey, "ctrl+alt+k");
        assert_eq!(cfg.search_hotkey, "ctrl+alt+f");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ai_is_off_by_default_and_existing_choices_are_kept() {
        assert!(!Config::default().ai_enabled, "new installs send nothing until the user opts in");
        let d = temp_dir("consent");
        std::fs::write(Config::path(&d), r#"{"ai_enabled": true, "model": "m"}"#).unwrap();
        let (cfg, _) = Config::load_checked(&d);
        assert!(cfg.ai_enabled && !cfg.ai_notice_seen, "existing users keep AI on and see the notice once");
        let _ = std::fs::remove_dir_all(&d);
    }}
