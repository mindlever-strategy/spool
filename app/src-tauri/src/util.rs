//! Small helpers for crash safety: poison-tolerant locks, a size-capped log file,
//! a panic hook that writes to that log, and a native error box for startup failures.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// Locks a mutex even if another thread panicked while holding it. The data inside is
/// plain settings and state that stay usable, so continuing is better than a second panic.
pub trait LockExt<T> {
    fn lock_safe(&self) -> MutexGuard<'_, T>;
}

impl<T> LockExt<T> for Mutex<T> {
    fn lock_safe(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Makes sure only one background worker runs, without losing work that arrives while it
/// is shutting down.
#[derive(Default)]
pub struct WorkerGate(std::sync::atomic::AtomicBool);

impl WorkerGate {
    /// True if the caller is now the one worker. False if a worker is already running.
    pub fn try_start(&self) -> bool {
        !self.0.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// The worker calls this when its queue looks empty. It releases the gate, then looks
    /// once more with `more_work`: anything queued after the last check but before the
    /// release would otherwise wait for the next kick. Returns true if the worker must keep going.
    pub fn finish(&self, more_work: impl FnOnce() -> bool) -> bool {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        more_work() && self.try_start()
    }
}

const LOG_NAME: &str = "debug.log";
/// When debug.log grows past this it is moved to debug.log.1 (replacing the older one).
const LOG_MAX_BYTES: u64 = 1_000_000;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Tells the panic hook where the data folder is. Call once the folder is known.
pub fn set_log_dir(dir: &Path) {
    let _ = LOG_DIR.set(dir.to_path_buf());
}

fn default_log_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("com.recallos.app"))
}

/// Appends a timestamped line to debug.log in `dir`, rotating the file when it gets large.
pub fn append_log(dir: &Path, msg: &str) {
    use std::io::Write;
    let path = dir.join(LOG_NAME);
    if std::fs::metadata(&path).map(|m| m.len() > LOG_MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join(format!("{LOG_NAME}.1")));
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{secs:.3} [pid {}] {msg}", std::process::id());
    }
}

/// Formats a panic as one log line: message, thread and source location.
pub fn describe_panic(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let msg = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".into());
    let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "unknown".into());
    let thread = std::thread::current();
    format!("PANIC on thread '{}' at {at}: {msg}", thread.name().unwrap_or("unnamed"))
}

/// Writes every panic to debug.log before the default handler runs. The release build uses
/// panic = "abort", so this line is the only trace of why the app disappeared.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let line = describe_panic(info);
        if let Some(dir) = LOG_DIR.get().cloned().or_else(default_log_dir) {
            let _ = std::fs::create_dir_all(&dir);
            append_log(&dir, &line);
        }
        previous(info);
    }));
}

/// Shows a blocking error message. Used when the app cannot start, before any window exists.
#[cfg(windows)]
pub fn fatal_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (t, x) = (wide(title), wide(text));
    unsafe {
        MessageBoxW(std::ptr::null_mut(), x.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

#[cfg(not(windows))]
pub fn fatal_box(title: &str, text: &str) {
    eprintln!("{title}: {text}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn lock_safe_survives_a_poisoned_mutex() {
        let m = Arc::new(Mutex::new(5));
        let m2 = Arc::clone(&m);
        let _ = std::thread::spawn(move || {
            let _guard = m2.lock().unwrap();
            panic!("poison it");
        })
        .join();
        assert!(m.lock().is_err(), "mutex should be poisoned");
        assert_eq!(*m.lock_safe(), 5);
        *m.lock_safe() = 6;
        assert_eq!(*m.lock_safe(), 6);
    }

    #[test]
    fn gate_allows_one_worker_and_catches_late_work() {
        let g = WorkerGate::default();
        assert!(g.try_start());
        assert!(!g.try_start(), "second kick must not start another worker");
        // Queue looks empty and stays empty: the worker stops and the gate is free again.
        assert!(!g.finish(|| false));
        assert!(g.try_start());
        // Work arrives between the last queue check and the release: the worker keeps going.
        assert!(g.finish(|| true));
        assert!(!g.try_start(), "the worker still owns the gate");
        // A new kick wins the gate during the re-check: the old worker steps aside.
        assert!(!g.finish(|| {
            assert!(g.try_start());
            true
        }));
    }

    #[test]
    fn log_rotates_when_large() {
        let dir = std::env::temp_dir().join(format!("recallos-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LOG_NAME), vec![b'x'; (LOG_MAX_BYTES + 1) as usize]).unwrap();
        append_log(&dir, "after rotation");
        assert!(dir.join("debug.log.1").exists());
        let fresh = std::fs::read_to_string(dir.join(LOG_NAME)).unwrap();
        assert!(fresh.contains("after rotation") && fresh.len() < 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn panic_description_has_message_and_location() {
        let (tx, rx) = std::sync::mpsc::channel();
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = tx.send(describe_panic(info));
        }));
        let _ = std::thread::Builder::new().name("t-test".into()).spawn(|| panic!("boom 42")).unwrap().join();
        std::panic::set_hook(prev);
        // Other tests may panic in parallel while the hook is swapped; keep only ours.
        let line = rx.try_iter().find(|l| l.contains("boom 42")).expect("hook saw our panic");
        assert!(line.contains("boom 42") && line.contains("t-test") && line.contains("util.rs"), "{line}");
    }
}
