//! CF_HTML ("HTML Format") fragment extraction (Req 1.2, 8.8).
//!
//! Accepts the raw clipboard bytes (ASCII header followed by HTML) or a plain
//! `text/html` string with no header. Never panics on hostile input.

const START_MARK: &[u8] = b"<!--StartFragment-->";
const END_MARK: &[u8] = b"<!--EndFragment-->";
/// The header is a handful of short ASCII lines; never scan further than this.
const MAX_HEADER_BYTES: usize = 1024;

#[derive(Default)]
struct Offsets {
    start_html: Option<usize>,
    end_html: Option<usize>,
    start_fragment: Option<usize>,
    end_fragment: Option<usize>,
}

fn parse_header(raw: &[u8]) -> Offsets {
    let mut out = Offsets::default();
    let head = &raw[..raw.len().min(MAX_HEADER_BYTES)];
    // The header ends where the HTML begins.
    let head = match head.iter().position(|&b| b == b'<') {
        Some(i) => &head[..i],
        None => head,
    };
    for line in head.split(|&b| b == b'\n') {
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let key = &line[..colon];
        let val = &line[colon + 1..];
        let Ok(val) = std::str::from_utf8(val) else {
            continue;
        };
        let Ok(n) = val.trim().parse::<usize>() else {
            continue;
        };
        match key {
            b"StartHTML" => out.start_html = Some(n),
            b"EndHTML" => out.end_html = Some(n),
            b"StartFragment" => out.start_fragment = Some(n),
            b"EndFragment" => out.end_fragment = Some(n),
            _ => {}
        }
    }
    out
}

fn range(raw: &[u8], start: Option<usize>, end: Option<usize>) -> Option<&[u8]> {
    let (s, e) = (start?, end?);
    if s < e && e <= raw.len() {
        Some(&raw[s..e])
    } else {
        None
    }
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

fn marker_range(raw: &[u8]) -> Option<&[u8]> {
    let s = find(raw, START_MARK, 0)? + START_MARK.len();
    let e = find(raw, END_MARK, s)?;
    Some(&raw[s..e])
}

/// Returns the HTML fragment as UTF-8 (invalid bytes replaced), or `None` when
/// the input is empty.
pub fn extract_fragment(raw: &[u8]) -> Option<String> {
    let h = parse_header(raw);
    let chosen = range(raw, h.start_fragment, h.end_fragment)
        .filter(|s| !s.is_empty())
        .or_else(|| marker_range(raw).filter(|s| !s.is_empty()))
        .or_else(|| range(raw, h.start_html, h.end_html))
        .unwrap_or(raw);
    if chosen.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(chosen).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(body: &str) -> Vec<u8> {
        // Fixed-width header so offsets are computable.
        let pre = "<html><body><!--StartFragment-->";
        let post = "<!--EndFragment--></body></html>";
        let hdr_len = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n".len();
        let sh = hdr_len;
        let sf = sh + pre.len();
        let ef = sf + body.len();
        let eh = ef + post.len();
        format!(
            "Version:0.9\r\nStartHTML:{sh:010}\r\nEndHTML:{eh:010}\r\nStartFragment:{sf:010}\r\nEndFragment:{ef:010}\r\n{pre}{body}{post}"
        )
        .into_bytes()
    }

    #[test]
    fn header_with_offsets() {
        let raw = build("<p>héllo 日本</p>");
        assert_eq!(extract_fragment(&raw).unwrap(), "<p>héllo 日本</p>");
    }

    #[test]
    fn no_header_plain_html() {
        assert_eq!(extract_fragment(b"<p>x</p>").unwrap(), "<p>x</p>");
    }

    #[test]
    fn markers_used_when_offsets_wrong() {
        let raw = b"Version:0.9\r\nStartFragment:9999\r\nEndFragment:5\r\n<b><!--StartFragment--><i>a</i><!--EndFragment--></b>";
        assert_eq!(extract_fragment(raw).unwrap(), "<i>a</i>");
    }

    #[test]
    fn html_range_when_no_markers() {
        let raw = b"StartHTML:0000000036\r\nEndHTML:0000000041\r\n<p>ab</p>tail";
        let s = extract_fragment(raw).unwrap();
        assert_eq!(s.len(), 5);
    }

    #[test]
    fn hostile_input_never_panics() {
        assert_eq!(extract_fragment(b""), None);
        assert!(extract_fragment(b"StartFragment:5\r\nEndFragment:2\r\n").is_some());
        assert!(extract_fragment(b"StartFragment:0\r\nEndFragment:99999999999999999999\r\n").is_some());
        assert!(extract_fragment(&[0xff, 0xfe, b'<', 0x80]).is_some());
        assert!(extract_fragment(b"<!--StartFragment-->").is_some());
        // Offset landing inside a multi-byte char must not panic.
        let raw = "StartFragment:00000030\nEndFragment:00000031\n日本語日本語".as_bytes();
        let _ = extract_fragment(raw);
    }
}
