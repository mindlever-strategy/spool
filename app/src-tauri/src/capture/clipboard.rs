//! Windows clipboard reader (Req 1.1, 1.5, 4.1, 8.8).
//!
//! Reads text, HTML and image channels in one open clipboard session. A failed
//! channel is skipped and reported by name only; no content ever reaches an error
//! value or a log line.

use crate::images::ImageFormatHint;

/// Upper bound for any single clipboard payload we are willing to copy out.
#[cfg(windows)]
const MAX_PAYLOAD_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub hint: ImageFormatHint,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    /// `CF_UNICODETEXT`, unchanged.
    pub text: Option<String>,
    /// The HTML fragment extracted from `"HTML Format"`.
    pub html: Option<String>,
    pub image: Option<ClipboardImage>,
}

/// Decode UTF-16 units up to the first NUL (or all of them when there is none).
pub fn utf16_until_nul(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// UTF-16 payload for `CF_UNICODETEXT`, little-endian bytes with a trailing NUL.
pub fn utf16_payload(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(|u| u.to_le_bytes())
        .collect()
}

/// Build a `"HTML Format"` payload around `fragment` with a freshly computed
/// header. All four offsets are byte offsets from the start of the payload,
/// written as 10-digit zero-padded decimals. The result ends with a NUL byte.
pub fn build_cf_html(fragment: &str) -> Vec<u8> {
    const PRE: &str = "<html><body>\r\n<!--StartFragment-->";
    const POST: &str = "<!--EndFragment-->\r\n</body></html>";
    let header = |sh: usize, eh: usize, sf: usize, ef: usize| {
        format!(
            "Version:0.9\r\nStartHTML:{sh:010}\r\nEndHTML:{eh:010}\r\nStartFragment:{sf:010}\r\nEndFragment:{ef:010}\r\n"
        )
    };
    // Fixed-width numbers make the header length independent of the values.
    let header_len = header(0, 0, 0, 0).len();
    let start_html = header_len;
    let start_fragment = start_html + PRE.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + POST.len();
    let mut out = header(start_html, end_html, start_fragment, end_fragment).into_bytes();
    out.extend_from_slice(PRE.as_bytes());
    out.extend_from_slice(fragment.as_bytes());
    out.extend_from_slice(POST.as_bytes());
    out.push(0);
    out
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::System::DataExchange::{EmptyClipboard, SetClipboardData};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
    use std::thread::sleep;
    use std::time::Duration;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_UNICODETEXT};

    const OPEN_ATTEMPTS: u32 = 5;
    const OPEN_RETRY_MS: u64 = 10;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn registered(name: &str) -> u32 {
        let w = wide(name);
        // SAFETY: `w` is a NUL-terminated UTF-16 string that outlives the call.
        unsafe { RegisterClipboardFormatW(w.as_ptr()) }
    }

    /// Open the clipboard (up to 5 attempts, 10 ms apart), run `f`, always close it.
    /// Returns `None` when the clipboard could not be opened.
    pub fn with_clipboard<T>(f: impl FnOnce() -> T) -> Option<T> {
        let mut opened = false;
        for attempt in 0..OPEN_ATTEMPTS {
            // SAFETY: a null owner window associates the clipboard with the current task.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                opened = true;
                break;
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                sleep(Duration::from_millis(OPEN_RETRY_MS));
            }
        }
        if !opened {
            return None;
        }
        // Close even if `f` panics.
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                // SAFETY: the clipboard was opened by this thread above.
                unsafe { CloseClipboard() };
            }
        }
        let _guard = Guard;
        Some(f())
    }

    /// Copy the bytes of one clipboard format. Must be called with the clipboard open.
    /// Reads at most `GlobalSize` bytes. `None` when the format is absent or unreadable.
    fn read_format_bytes(format: u32) -> Option<Vec<u8>> {
        if format == 0 {
            return None;
        }
        // SAFETY: the clipboard is open (callers run inside `with_clipboard`).
        unsafe {
            if IsClipboardFormatAvailable(format) == 0 {
                return None;
            }
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return None;
            }
            let size = GlobalSize(handle);
            if size == 0 || size > MAX_PAYLOAD_BYTES {
                return None;
            }
            let ptr = GlobalLock(handle) as *const u8;
            if ptr.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
            GlobalUnlock(handle);
            Some(bytes)
        }
    }

    fn read_text() -> Option<String> {
        let bytes = read_format_bytes(CF_UNICODETEXT as u32)?;
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some(utf16_until_nul(&units))
    }

    fn read_html(format: u32) -> Option<String> {
        let mut bytes = read_format_bytes(format)?;
        // CF_HTML is NUL-terminated inside a possibly larger block.
        if let Some(i) = bytes.iter().position(|&b| b == 0) {
            bytes.truncate(i);
        }
        super::super::cf_html::extract_fragment(&bytes)
    }

    fn read_image(png_format: u32) -> Option<ClipboardImage> {
        let candidates = [
            (png_format, ImageFormatHint::Png),
            (CF_DIBV5 as u32, ImageFormatHint::DibV5),
            (CF_DIB as u32, ImageFormatHint::Dib),
        ];
        for (format, hint) in candidates {
            // SAFETY: the clipboard is open.
            let present = format != 0 && unsafe { IsClipboardFormatAvailable(format) } != 0;
            if !present {
                continue;
            }
            return read_format_bytes(format).map(|bytes| ClipboardImage { bytes, hint });
        }
        None
    }

    fn present(format: u32) -> bool {
        // SAFETY: the clipboard is open.
        format != 0 && unsafe { IsClipboardFormatAvailable(format) } != 0
    }

    pub fn read_clipboard_snapshot() -> (ClipboardSnapshot, Vec<&'static str>) {
        let html_format = registered("HTML Format");
        let png_format = registered("PNG");
        let result = with_clipboard(|| {
            let mut snap = ClipboardSnapshot::default();
            let mut errors: Vec<&'static str> = Vec::new();

            if present(CF_UNICODETEXT as u32) {
                match read_text() {
                    Some(t) => snap.text = Some(t),
                    None => errors.push("text"),
                }
            }
            if present(html_format) {
                match read_html(html_format) {
                    Some(h) => snap.html = Some(h),
                    None => errors.push("html"),
                }
            }
            if present(png_format) || present(CF_DIBV5 as u32) || present(CF_DIB as u32) {
                match read_image(png_format) {
                    Some(i) => snap.image = Some(i),
                    None => errors.push("image"),
                }
            }
            (snap, errors)
        });
        // Clipboard busy: every channel is unreadable.
        result.unwrap_or_else(|| (ClipboardSnapshot::default(), vec!["text", "html", "image"]))
    }

    /// Place `bytes` on the open clipboard under `format`. Returns success.
    fn set_format(format: u32, bytes: &[u8]) -> bool {
        if format == 0 || bytes.is_empty() {
            return false;
        }
        // SAFETY: the clipboard is open. On success the system owns the memory;
        // on failure we free it ourselves.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if handle.is_null() {
                return false;
            }
            let ptr = GlobalLock(handle) as *mut u8;
            if ptr.is_null() {
                GlobalFree(handle);
                return false;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            GlobalUnlock(handle);
            if SetClipboardData(format, handle).is_null() {
                GlobalFree(handle);
                return false;
            }
            true
        }
    }

    /// Put `previous` back on the clipboard. Returns the names of formats that failed.
    /// An empty snapshot just clears the clipboard.
    pub fn restore_clipboard(previous: &ClipboardSnapshot) -> Vec<&'static str> {
        let html_format = registered("HTML Format");
        let png_format = registered("PNG");
        let result = with_clipboard(|| {
            let mut failed: Vec<&'static str> = Vec::new();
            // SAFETY: the clipboard is open.
            if unsafe { EmptyClipboard() } == 0 {
                // Without ownership no format can be set.
                return vec!["text", "html", "image"]
                    .into_iter()
                    .filter(|n| match *n {
                        "text" => previous.text.is_some(),
                        "html" => previous.html.is_some(),
                        _ => previous.image.is_some(),
                    })
                    .collect();
            }
            if let Some(t) = &previous.text {
                if !set_format(CF_UNICODETEXT as u32, &utf16_payload(t)) {
                    failed.push("text");
                }
            }
            if let Some(h) = &previous.html {
                if !set_format(html_format, &build_cf_html(h)) {
                    failed.push("html");
                }
            }
            if let Some(img) = &previous.image {
                let format = match img.hint {
                    ImageFormatHint::Png => png_format,
                    ImageFormatHint::DibV5 => CF_DIBV5 as u32,
                    ImageFormatHint::Dib => CF_DIB as u32,
                    ImageFormatHint::Unknown => 0,
                };
                if !set_format(format, &img.bytes) {
                    failed.push("image");
                }
            }
            failed
        });
        result.unwrap_or_else(|| {
            let mut v = Vec::new();
            if previous.text.is_some() {
                v.push("text");
            }
            if previous.html.is_some() {
                v.push("html");
            }
            if previous.image.is_some() {
                v.push("image");
            }
            v
        })
    }

    /// Manual smoke check against the real clipboard. Never run by default.
    #[cfg(test)]
    #[test]
    #[ignore = "reads the real Windows clipboard"]
    fn live_snapshot_smoke() {
        let (_snap, _errors) = read_clipboard_snapshot();
    }
}

#[cfg(windows)]
pub use imp::{read_clipboard_snapshot, restore_clipboard};

#[cfg(test)]
mod tests {
    use super::*;

    fn field(raw: &str, name: &str) -> usize {
        let i = raw.find(name).unwrap() + name.len();
        raw[i..i + 10].parse().unwrap()
    }

    #[test]
    fn cf_html_offsets_are_byte_accurate() {
        let frag = "<p>héllo 日本</p>";
        let bytes = build_cf_html(frag);
        assert_eq!(*bytes.last().unwrap(), 0);
        let raw = String::from_utf8(bytes[..bytes.len() - 1].to_vec()).unwrap();
        let (sh, eh) = (field(&raw, "StartHTML:"), field(&raw, "EndHTML:"));
        let (sf, ef) = (field(&raw, "StartFragment:"), field(&raw, "EndFragment:"));
        assert_eq!(&raw.as_bytes()[sf..ef], frag.as_bytes());
        assert_eq!(eh, raw.len());
        assert!(raw[sh..].starts_with("<html>"));
        assert!(raw[..sf].ends_with("<!--StartFragment-->"));
        assert!(raw[ef..].starts_with("<!--EndFragment-->"));
    }

    #[test]
    fn cf_html_round_trips_through_reader() {
        let bytes = build_cf_html("<b>x</b>");
        let trimmed = &bytes[..bytes.len() - 1];
        assert_eq!(
            super::super::cf_html::extract_fragment(trimmed).unwrap(),
            "<b>x</b>"
        );
    }

    #[test]
    fn utf16_payload_is_nul_terminated() {
        assert_eq!(utf16_payload("a"), vec![b'a', 0, 0, 0]);
        assert_eq!(utf16_payload(""), vec![0, 0]);
    }
}
