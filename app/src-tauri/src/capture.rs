//! Grabs the selected text from whatever window is in front, without a browser extension:
//! remember the foreground window, send Ctrl+C, read the clipboard, then put the old
//! clipboard text back.

use crate::images::{prepare_image, ImageError, PreparedImage};
use crate::markdown::{capture_text, strip_image_refs, ConvertedText};
use clipboard::ClipboardSnapshot;
use serde::Serialize;
#[cfg(windows)]
use std::thread::sleep;
#[cfg(windows)]
use std::time::{Duration, Instant};

pub mod cf_html;
pub mod clipboard;
#[cfg(test)]
mod cf_html_tests;
#[cfg(test)]
mod clipboard_tests;

#[derive(Debug, Clone, Default, Serialize)]
pub struct CapturePayload {
    /// Text that was selected in the source window, converted to Markdown when the source
    /// offered HTML (empty when nothing was selected or the selection was an image).
    pub selected: String,
    /// What was on the clipboard before capture, offered as a fallback.
    pub clipboard: String,
    pub source_app: String,
    pub source_title: String,
    /// A one-off project to pre-select in the save popup (`None` = the Inbox).
    /// Only meaningful when `has_project_override` is true; otherwise the popup
    /// falls back to the bubble's current project, same as a hotkey capture.
    pub project_id: Option<i64>,
    pub has_project_override: bool,
    /// `selected` is the plain text because rich content was missing or unusable (Req 8.6).
    pub plain_text_fallback: bool,
    /// An image staged for the popup (its bytes stay in the backend, `get_pending_image`).
    pub pending_image: Option<PendingImage>,
    /// Why the selected image could not be used (approved wording, Req 4.8, 4.10, 10.9).
    pub image_error: Option<String>,
    /// `clipboard` is the plain text because rich content was missing or unusable.
    pub clipboard_plain_text_fallback: bool,
    /// An image that was on the clipboard before capture, offered as a fallback (Req 1.6).
    pub clipboard_image: Option<PendingImage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PendingImage {
    pub width: u32,
    pub height: u32,
}

impl PendingImage {
    pub fn of(p: &PreparedImage) -> Self {
        PendingImage { width: p.width, height: p.height }
    }
}

/// What a hotkey capture produced: the payload for the popup, plus images staged in memory
/// (never serialized) and channel names to write to `debug.log`.
#[derive(Debug, Default)]
pub struct Grabbed {
    pub payload: CapturePayload,
    pub staged_image: Option<PreparedImage>,
    pub staged_clipboard_image: Option<PreparedImage>,
    /// Log lines naming only a component or clipboard channel (Req 1.4, 1.5, 8.2).
    pub log_lines: Vec<String>,
}

/// How one clipboard snapshot is to be saved.
#[derive(Debug)]
pub struct Decision {
    pub text: ConvertedText,
    /// `Some` only when the image is what gets saved: the clipboard held an image and the rich
    /// content had no text character apart from image references (Req 4.1, 4.4, 4.5).
    pub image: Option<Result<PreparedImage, ImageError>>,
}

/// True when the snapshot holds anything at all.
pub fn snapshot_has_content(snap: &ClipboardSnapshot) -> bool {
    snap.text.as_deref().is_some_and(|t| !t.is_empty()) || snap.html.is_some() || snap.image.is_some()
}

/// The image-versus-text rule. Pure, so it is tested without a clipboard.
pub fn decide(snap: &ClipboardSnapshot) -> Decision {
    let plain = snap.text.as_deref().unwrap_or("");
    let text = capture_text(snap.html.as_deref(), plain);
    let has_text = !strip_image_refs(&text.text).trim().is_empty();
    let image = match &snap.image {
        Some(img) if !has_text => Some(prepare_image(&img.bytes, img.hint)),
        _ => None,
    };
    Decision { text, image }
}

/// Fills `log_lines` with the component that failed during conversion, if any.
fn note_failure(log: &mut Vec<String>, text: &ConvertedText) {
    if let Some(c) = text.failed_component {
        log.push(format!("capture: {c} failed, saved as plain text"));
    }
}

/// Builds the result of a capture from the clipboard before Ctrl+C (`previous`) and the
/// selection result after it (`None` when nothing was copied). Pure apart from image work.
pub fn assemble(previous: &ClipboardSnapshot, selection: Option<&ClipboardSnapshot>, fg: &Foreground) -> Grabbed {
    let mut g = Grabbed::default();
    g.payload.source_app = fg.process.clone();
    g.payload.source_title = fg.title.clone();

    // The previous clipboard, converted by the same pipeline, is always offered as text.
    let prev = capture_text(previous.html.as_deref(), previous.text.as_deref().unwrap_or(""));
    note_failure(&mut g.log_lines, &prev);
    g.payload.clipboard = prev.text;
    g.payload.clipboard_plain_text_fallback = prev.plain_text_fallback;

    match selection.filter(|s| snapshot_has_content(s)) {
        Some(sel) => {
            let d = decide(sel);
            note_failure(&mut g.log_lines, &d.text);
            match d.image {
                Some(Ok(img)) => {
                    g.payload.pending_image = Some(PendingImage::of(&img));
                    g.staged_image = Some(img);
                }
                Some(Err(e)) => g.payload.image_error = Some(e.to_string()),
                None => {
                    g.payload.selected = d.text.text;
                    g.payload.plain_text_fallback = d.text.plain_text_fallback;
                }
            }
        }
        None => {
            // Req 1.6: offer the previous clipboard, its image included.
            if let Some(img) = &previous.image {
                if let Ok(p) = prepare_image(&img.bytes, img.hint) {
                    g.payload.clipboard_image = Some(PendingImage::of(&p));
                    g.staged_clipboard_image = Some(p);
                }
            }
        }
    }
    g
}

#[derive(Debug, Clone, Default)]
pub struct Foreground {
    pub title: String,
    pub process: String,
    pub pid: u32,
}

#[cfg(windows)]
mod win {
    use super::Foreground;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    };

    pub fn foreground() -> Foreground {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return Foreground::default();
            }
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);

            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let mut process = String::new();
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !h.is_null() {
                let mut pbuf = [0u16; 1024];
                let mut len = pbuf.len() as u32;
                if QueryFullProcessImageNameW(h, 0, pbuf.as_mut_ptr(), &mut len) != 0 {
                    let full = String::from_utf16_lossy(&pbuf[..len as usize]);
                    process = full.rsplit('\\').next().unwrap_or(&full).to_string();
                }
                CloseHandle(h);
            }
            Foreground { title, process, pid }
        }
    }

    pub fn clipboard_seq() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    fn key_down(vk: u16) -> bool {
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }

    pub fn modifiers_down() -> bool {
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].iter().any(|vk| key_down(*vk))
    }

    fn key(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    pub fn send_ctrl_c() {
        const VK_C: u16 = 0x43;
        let inputs = [key(VK_CONTROL, false), key(VK_C, false), key(VK_C, true), key(VK_CONTROL, true)];
        unsafe {
            SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }
}

/// The window in front right now as (process, title), unless it belongs to RecallOS.
/// During a drag-and-drop the app you're dragging from stays in front, so this names the source.
#[cfg(windows)]
pub fn foreground_source(own_pid: u32) -> (String, String) {
    let fg = win::foreground();
    if fg.pid == own_pid { (String::new(), String::new()) } else { (fg.process, fg.title) }
}

#[cfg(not(windows))]
pub fn foreground_source(_own_pid: u32) -> (String, String) {
    (String::new(), String::new())
}

/// Copies the current selection out of the foreground window. Must run off the UI thread:
/// it waits for the hotkey's modifier keys to be released before sending Ctrl+C,
/// otherwise the target app would see Ctrl+Alt+C.
///
/// Every clipboard channel (text, HTML, image) is read before Ctrl+C so it can be put back,
/// and read again in one pass once the copy lands (Req 1.1, 1.3).
#[cfg(windows)]
pub fn grab(own_pid: u32) -> Grabbed {
    let fg = win::foreground();
    let mut log_lines = Vec::new();
    let (previous, read_errors) = clipboard::read_clipboard_snapshot();
    for ch in read_errors {
        log_lines.push(format!("capture: could not read clipboard {ch} (before copy)"));
    }

    let mut selection: Option<ClipboardSnapshot> = None;
    if fg.pid != own_pid {
        let start = Instant::now();
        while win::modifiers_down() && start.elapsed() < Duration::from_millis(1200) {
            sleep(Duration::from_millis(10));
        }
        let before = win::clipboard_seq();
        win::send_ctrl_c();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            sleep(Duration::from_millis(15));
            if win::clipboard_seq() != before {
                // Give the source app a moment to finish writing all formats.
                sleep(Duration::from_millis(40));
                let (snap, errors) = clipboard::read_clipboard_snapshot();
                for ch in errors {
                    log_lines.push(format!("capture: could not read clipboard {ch}"));
                }
                selection = Some(snap);
                // Put back what the user had on the clipboard, every format we read.
                for ch in clipboard::restore_clipboard(&previous) {
                    log_lines.push(format!("capture: could not restore clipboard {ch}"));
                }
                break;
            }
        }
    }

    let mut g = assemble(&previous, selection.as_ref(), &fg);
    log_lines.append(&mut g.log_lines);
    g.log_lines = log_lines;
    g
}

#[cfg(not(windows))]
pub fn grab(_own_pid: u32) -> Grabbed {
    clipboard_offer()
}

/// The clipboard as it is now, offered with no selection (tray "Capture"). Reads every
/// channel and changes nothing on the clipboard.
#[cfg(windows)]
pub fn clipboard_offer() -> Grabbed {
    let (previous, errors) = clipboard::read_clipboard_snapshot();
    let mut g = assemble(&previous, None, &Foreground::default());
    for ch in errors {
        g.log_lines.insert(0, format!("capture: could not read clipboard {ch}"));
    }
    g
}

#[cfg(not(windows))]
pub fn clipboard_offer() -> Grabbed {
    let text = arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok());
    let previous = ClipboardSnapshot { text, ..Default::default() };
    assemble(&previous, None, &Foreground::default())
}

/// Best guess at which AI or app the window belongs to, from its title and process.
pub fn friendly_source(process: &str, title: &str) -> String {
    let t = title.to_lowercase();
    let known = [
        ("chatgpt", "ChatGPT"),
        ("claude", "Claude"),
        ("gemini", "Gemini"),
        ("perplexity", "Perplexity"),
        ("copilot", "Copilot"),
    ];
    for (needle, name) in known {
        if t.contains(needle) {
            return name.to_string();
        }
    }
    let p = process.trim_end_matches(".exe").trim_end_matches(".EXE");
    match p.to_lowercase().as_str() {
        "chrome" => "Chrome".into(),
        "msedge" => "Edge".into(),
        "firefox" => "Firefox".into(),
        "code" => "VS Code".into(),
        "" => String::new(),
        _ => p.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::friendly_source;

    #[test]
    fn names_ai_sources() {
        assert_eq!(friendly_source("chrome.exe", "Pricing ideas - ChatGPT - Google Chrome"), "ChatGPT");
        assert_eq!(friendly_source("Claude.exe", "Claude"), "Claude");
        assert_eq!(friendly_source("msedge.exe", "Some page"), "Edge");
        assert_eq!(friendly_source("notepad.exe", "notes.txt"), "notepad");
    }

    #[test]
    fn names_every_supported_ai_tool_from_the_title() {
        let cases = [
            ("chrome.exe", "Pricing ideas - ChatGPT - Google Chrome", "ChatGPT"),
            ("msedge.exe", "Claude - Microsoft Edge", "Claude"),
            ("firefox.exe", "Gemini - Mozilla Firefox", "Gemini"),
            ("chrome.exe", "laptops | Perplexity - Google Chrome", "Perplexity"),
            ("Copilot.exe", "Microsoft Copilot", "Copilot"),
        ];
        for (process, title, want) in cases {
            assert_eq!(friendly_source(process, title), want, "{title}");
        }
    }

    #[test]
    fn unknown_tools_keep_the_process_name() {
        assert_eq!(friendly_source("SomeNewAI.exe", "Answer window"), "SomeNewAI");
        assert_eq!(friendly_source("obsidian.exe", "vault"), "obsidian");
        assert_eq!(friendly_source("", ""), "");
    }

    #[test]
    fn converted_content_is_the_same_for_every_source_label() {
        // The conversion takes no source: the same HTML gives the same Markdown whatever
        // window it came from (Req 14.4, 14.5).
        use super::{assemble, clipboard::ClipboardSnapshot, Foreground};
        let html = "<h2>Plan</h2><ul><li>one</li></ul><button>Copy</button>";
        let sel = ClipboardSnapshot { text: Some("Plan one".into()), html: Some(html.into()), image: None };
        let titles = ["x - ChatGPT", "Claude", "Gemini", "Perplexity", "Copilot", "Notes"];
        let outputs: Vec<String> = titles
            .iter()
            .map(|t| {
                let fg = Foreground { title: t.to_string(), process: "chrome.exe".into(), pid: 9 };
                assemble(&ClipboardSnapshot::default(), Some(&sel), &fg).payload.selected
            })
            .collect();
        assert!(outputs.iter().all(|o| o == "## Plan\n\n- one"), "{outputs:?}");
    }
}
