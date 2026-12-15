//! Image file names and safe file I/O for the image store.
//!
//! File names are generated (32 lowercase hex characters plus `.png`) and
//! validated by exact pattern, so a stored name can never carry a directory
//! component. Error texts never echo image bytes or user text.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Where the clipboard said the image bytes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormatHint {
    Png,
    Dib,
    DibV5,
    Unknown,
}

#[derive(Debug)]
pub enum ImageError {
    TooLarge,
    Unsupported(String),
    Unreadable,
    InvalidName,
    Io(std::io::Error),
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Wording approved in ui-approvals/capture-popup.md.
            ImageError::TooLarge => {
                write!(f, "This image is over the 10 MB limit, so it wasn't saved.")
            }
            ImageError::Unsupported(format) if format.is_empty() => {
                write!(f, "This image format isn't supported.")
            }
            ImageError::Unsupported(format) => {
                write!(f, "Can't save this image. {format} images aren't supported.")
            }
            ImageError::Unreadable => {
                write!(f, "This image could not be read, so it wasn't saved.")
            }
            ImageError::InvalidName => write!(f, "invalid image file name"),
            ImageError::Io(e) => write!(f, "image file error: {:?}", e.kind()),
        }
    }
}

impl std::error::Error for ImageError {}

impl From<std::io::Error> for ImageError {
    fn from(e: std::io::Error) -> Self {
        ImageError::Io(e)
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// 16 CSPRNG bytes as lowercase hex plus `.png`.
pub fn new_file_name() -> String {
    let bytes: [u8; 16] = rand::random();
    format!("{}.png", hex_lower(&bytes))
}

/// Accepts exactly `^[0-9a-f]{32}\.png$`.
pub fn is_valid_file_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 36
        && &b[32..] == b".png"
        && b[..32].iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn checked_path(images_dir: &Path, file_name: &str) -> Result<PathBuf, ImageError> {
    if !is_valid_file_name(file_name) {
        return Err(ImageError::InvalidName);
    }
    Ok(images_dir.join(file_name))
}

/// Write `png_bytes` to `images_dir/file_name` via a sibling temp file.
/// Never overwrites an existing file; removes the temp file on any failure.
pub fn write_atomic(
    images_dir: &Path,
    file_name: &str,
    png_bytes: &[u8],
) -> Result<(), ImageError> {
    let final_path = checked_path(images_dir, file_name)?;
    fs::create_dir_all(images_dir)?;
    if final_path.exists() {
        return Err(ImageError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "image file already exists",
        )));
    }
    let tmp_path = images_dir.join(format!(".{}.tmp", new_file_name()));
    let result = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(png_bytes)?;
        f.sync_all()?;
        drop(f);
        // Windows rename fails if the target exists, so a race with another
        // writer also surfaces as an error rather than an overwrite.
        fs::rename(&tmp_path, &final_path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(ImageError::Io(e));
    }
    Ok(())
}

/// Read an image file after validating its name.
pub fn read_checked(images_dir: &Path, file_name: &str) -> Result<Vec<u8>, ImageError> {
    let path = checked_path(images_dir, file_name)?;
    Ok(fs::read(path)?)
}

/// Delete an image file after validating its name. A missing file is fine.
pub fn delete_checked(images_dir: &Path, file_name: &str) -> Result<(), ImageError> {
    let path = checked_path(images_dir, file_name)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ImageError::Io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("recallos_names_{tag}_{}", new_file_name()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn generated_names_are_valid_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            let n = new_file_name();
            assert!(is_valid_file_name(&n));
            assert!(seen.insert(n));
        }
    }

    #[test]
    fn hostile_names_are_rejected() {
        let ok = "0123456789abcdef0123456789abcdef.png";
        assert!(is_valid_file_name(ok));
        for bad in [
            "",
            "../0123456789abcdef0123456789abcdef.png",
            "a/0123456789abcdef0123456789abcdef.png",
            "a\\0123456789abcdef0123456789abcdef.png",
            "C:0123456789abcdef0123456789abcdef.png",
            "0123456789ABCDEF0123456789abcdef.png",
            "0123456789abcdef0123456789abcde.png",
            "0123456789abcdef0123456789abcdef0.png",
            "0123456789abcdef0123456789abcdef.png ",
            "0123456789abcdef0123456789abcdef.PNG",
            "0123456789abcdef0123456789abcdef.png\0",
        ] {
            assert!(!is_valid_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn write_read_delete_roundtrip_and_no_overwrite() {
        let dir = temp_dir("rw");
        let name = new_file_name();
        write_atomic(&dir, &name, b"one").unwrap();
        assert!(write_atomic(&dir, &name, b"two").is_err());
        assert_eq!(read_checked(&dir, &name).unwrap(), b"one");
        // no temp files left behind
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        delete_checked(&dir, &name).unwrap();
        delete_checked(&dir, &name).unwrap();
        assert!(read_checked(&dir, &name).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_names_never_touch_disk() {
        let dir = temp_dir("bad");
        assert!(matches!(
            write_atomic(&dir, "../x.png", b"x"),
            Err(ImageError::InvalidName)
        ));
        assert!(matches!(read_checked(&dir, "x"), Err(ImageError::InvalidName)));
        assert!(matches!(delete_checked(&dir, "x"), Err(ImageError::InvalidName)));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
