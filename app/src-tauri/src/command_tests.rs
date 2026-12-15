//! Command-level tests. They call the inner functions behind the Tauri commands with a temp
//! data folder and a temp database, never the command macros or a real window.
mod text_path;
mod image_path;
mod delete_paths;
mod remote;
mod export_pack;

use rusqlite::Connection;
use std::path::{Path, PathBuf};

/// A temp data folder holding `recallos.db`, removed when dropped.
pub(crate) struct Env {
    pub dir: PathBuf,
    pub conn: Connection,
}

impl Env {
    pub fn new(name: &str) -> Env {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("recallos-cmd-{name}-{}-{nanos}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::db::open(&dir.join("recallos.db")).unwrap();
        Env { dir, conn }
    }

    pub fn images_dir(&self) -> PathBuf {
        self.dir.join("images")
    }

    pub fn debug_log(&self) -> String {
        std::fs::read_to_string(self.dir.join("debug.log")).unwrap_or_default()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Number of files in a folder (0 when it does not exist).
pub(crate) fn file_count(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|r| r.filter_map(Result::ok).filter(|e| e.path().is_file()).count()).unwrap_or(0)
}

/// A small PNG with distinct pixels per `seed`.
pub(crate) fn png(w: u32, h: u32, seed: u8) -> Vec<u8> {
    use image::{ImageEncoder, RgbaImage};
    let img = RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8 ^ seed, y as u8, seed, 255]));
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    out
}
