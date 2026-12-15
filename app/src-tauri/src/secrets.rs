//! Keeps the Anthropic API key in Windows Credential Manager instead of config.json.

use crate::config::Config;
use std::path::Path;

const SERVICE: &str = "com.recallos.app";
const ACCOUNT: &str = "anthropic-api-key";

/// Where the key is kept. The real one is the Windows credential store; tests use a fake.
pub trait SecretStore: Send + Sync {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, secret: &str) -> Result<(), String>;
    /// Removing a key that is not there is not an error.
    fn delete(&self) -> Result<(), String>;
}

pub struct KeyringStore;

impl KeyringStore {
    fn entry() -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, ACCOUNT).map_err(|e| e.to_string())
    }
}

impl SecretStore for KeyringStore {
    fn get(&self) -> Result<Option<String>, String> {
        match Self::entry()?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, secret: &str) -> Result<(), String> {
        Self::entry()?.set_password(secret).map_err(|e| e.to_string())
    }

    fn delete(&self) -> Result<(), String> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Run once at startup. Reads the key from the credential store. If an older config.json still
/// holds a key, copies it into the store first and then rewrites config.json without it.
/// If the store refuses, the key stays in the file so it is never lost. Returns a note for the log.
pub fn load_and_migrate(cfg: &mut Config, store: &dyn SecretStore, dir: &Path) -> Option<String> {
    let legacy = cfg.api_key.trim().to_string();
    if !legacy.is_empty() {
        return match store.set(&legacy) {
            Ok(()) => {
                cfg.stored_key = legacy;
                cfg.api_key.clear();
                match cfg.save(dir) {
                    Ok(()) => Some("API key moved from config.json to Windows Credential Manager".into()),
                    Err(e) => Some(format!(
                        "API key copied to Windows Credential Manager, but config.json could not be rewritten ({e}); \
                         it will be retried at the next start"
                    )),
                }
            }
            Err(e) => Some(format!("Credential Manager refused the API key ({e}); it stays in config.json for now")),
        };
    }
    match store.get() {
        Ok(Some(k)) => {
            cfg.stored_key = k;
            None
        }
        Ok(None) => None,
        Err(e) => Some(format!("Could not read the API key from Credential Manager: {e}")),
    }
}

/// Applies a key change from Settings. An empty key removes it everywhere. A new key must reach
/// the credential store; if it cannot, this fails and nothing changes, so the key never
/// silently ends up in a plain text file.
pub fn set_key(cfg: &mut Config, store: &dyn SecretStore, new_key: &str) -> Result<(), String> {
    let k = new_key.trim();
    if k.is_empty() {
        store.delete().map_err(|e| format!("Could not remove the key from Windows Credential Manager: {e}"))?;
        cfg.stored_key.clear();
        cfg.api_key.clear();
    } else {
        store.set(k).map_err(|e| format!("Could not save the key to Windows Credential Manager: {e}"))?;
        cfg.stored_key = k.to_string();
        cfg.api_key.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        value: Mutex<Option<String>>,
        fail_set: bool,
    }
    impl SecretStore for Fake {
        fn get(&self) -> Result<Option<String>, String> {
            Ok(self.value.lock().unwrap().clone())
        }
        fn set(&self, s: &str) -> Result<(), String> {
            if self.fail_set {
                return Err("store unavailable".into());
            }
            *self.value.lock().unwrap() = Some(s.to_string());
            Ok(())
        }
        fn delete(&self) -> Result<(), String> {
            *self.value.lock().unwrap() = None;
            Ok(())
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("recallos-sec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Talks to the real Windows Credential Manager with a throwaway account name.
    /// Run with: cargo test real_credential_manager -- --ignored
    #[test]
    #[ignore]
    fn real_credential_manager_roundtrip() {
        let e = keyring::Entry::new(SERVICE, "recallos-selftest").unwrap();
        e.set_password("sk-ant-selftest").unwrap();
        assert_eq!(e.get_password().unwrap(), "sk-ant-selftest");
        e.delete_credential().unwrap();
        assert!(matches!(e.get_password(), Err(keyring::Error::NoEntry)));
    }

    #[test]
    fn legacy_key_moves_to_the_store_and_leaves_the_file() {
        let d = dir("migrate");
        let mut cfg = Config { api_key: "sk-ant-secret".into(), ..Config::default() };
        cfg.save(&d).unwrap();
        let store = Fake::default();
        let note = load_and_migrate(&mut cfg, &store, &d).unwrap();
        assert!(note.contains("moved"));
        assert_eq!(store.get().unwrap().as_deref(), Some("sk-ant-secret"));
        assert_eq!(cfg.effective_key().as_deref(), Some("sk-ant-secret"));
        let file = std::fs::read_to_string(Config::path(&d)).unwrap();
        assert!(!file.contains("sk-ant-secret") && !file.contains("api_key"), "{file}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn refused_migration_keeps_the_key_in_the_file() {
        let d = dir("refused");
        let mut cfg = Config { api_key: "sk-ant-secret".into(), ..Config::default() };
        cfg.save(&d).unwrap();
        let store = Fake { fail_set: true, ..Default::default() };
        let note = load_and_migrate(&mut cfg, &store, &d).unwrap();
        assert!(note.contains("stays in config.json"));
        assert_eq!(cfg.effective_key().as_deref(), Some("sk-ant-secret"));
        assert!(std::fs::read_to_string(Config::path(&d)).unwrap().contains("sk-ant-secret"));
        // The note for the log must not contain the key.
        assert!(!note.contains("sk-ant-secret"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn startup_reads_an_existing_stored_key() {
        let d = dir("read");
        let store = Fake::default();
        store.set("sk-ant-from-store").unwrap();
        let mut cfg = Config::default();
        assert!(load_and_migrate(&mut cfg, &store, &d).is_none());
        assert!(cfg.has_saved_key());
        assert_eq!(cfg.effective_key().as_deref(), Some("sk-ant-from-store"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn set_key_never_writes_the_file_and_fails_loudly() {
        let d = dir("set");
        let mut cfg = Config::default();
        let store = Fake::default();
        set_key(&mut cfg, &store, "  sk-ant-new  ").unwrap();
        assert_eq!(store.get().unwrap().as_deref(), Some("sk-ant-new"));
        cfg.save(&d).unwrap();
        assert!(!std::fs::read_to_string(Config::path(&d)).unwrap().contains("sk-ant-new"));

        let broken = Fake { fail_set: true, ..Default::default() };
        let mut cfg2 = Config::default();
        let e = set_key(&mut cfg2, &broken, "sk-ant-x").unwrap_err();
        assert!(e.contains("Credential Manager") && !e.contains("sk-ant-x"));
        assert!(!cfg2.has_saved_key(), "failed save changes nothing");

        set_key(&mut cfg, &store, "").unwrap();
        assert!(store.get().unwrap().is_none() && !cfg.has_saved_key());
        let _ = std::fs::remove_dir_all(&d);
    }
}
