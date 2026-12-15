//! Image serving, remote image loading and the CSP (task 15.3).

use super::{png, Env};
use crate::{image_data_url, read_image_in, remote_image_url_ok, sniff_image_type};

#[test]
fn get_image_rejects_bad_names_without_reading_any_file() {
    let env = Env::new("serve-bad");
    let imgs = env.images_dir();
    std::fs::create_dir_all(&imgs).unwrap();
    // Decoys a path-traversal or absolute name could reach.
    std::fs::write(env.dir.join("x.png"), b"decoy").unwrap();
    let valid = "0123456789abcdef0123456789abcdef.png";
    for name in [
        "../x.png",
        "..\\x.png",
        "C:\\x.png",
        "C:/x.png",
        &format!("{valid} "),
        "0123456789ABCDEF0123456789ABCDEF.png",
        "",
    ] {
        assert_eq!(read_image_in(&imgs, name).unwrap_err(), "invalid image file name", "{name:?}");
    }
    // A valid name that does not exist is an error too, with no path in the message.
    let e = read_image_in(&imgs, valid).unwrap_err();
    assert!(!e.contains('\\') && !e.contains('/') && !e.contains(valid), "{e}");
}

#[test]
fn get_image_returns_the_exact_stored_bytes() {
    let env = Env::new("serve-ok");
    let imgs = env.images_dir();
    let name = crate::images::new_file_name();
    let bytes = png(3, 2, 9);
    crate::images::write_atomic(&imgs, &name, &bytes).unwrap();
    assert_eq!(read_image_in(&imgs, &name).unwrap(), bytes);
}

#[test]
fn sniffing_accepts_raster_images_only() {
    assert_eq!(sniff_image_type(&png(1, 1, 0)), Some("png"));
    assert_eq!(sniff_image_type(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), Some("jpeg"));
    assert_eq!(sniff_image_type(b"GIF89a\x01\x00\x01\x00"), Some("gif"));
    assert_eq!(sniff_image_type(b"RIFF\x24\x00\x00\x00WEBPVP8 "), Some("webp"));
    let mut bmp = b"BM".to_vec();
    bmp.resize(30, 0);
    assert_eq!(sniff_image_type(&bmp), Some("bmp"));
    for body in [
        &b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"[..],
        b"<?xml version=\"1.0\"?><svg/>",
        b"<!DOCTYPE html><html><img src=x onerror=alert(1)></html>",
        b"",
        b"BM",
    ] {
        assert_eq!(sniff_image_type(body), None, "{:?}", String::from_utf8_lossy(body));
    }
}

#[test]
fn data_url_names_the_sniffed_type() {
    let url = image_data_url(&png(1, 1, 0)).unwrap();
    assert!(url.starts_with("data:image/png;base64,iVBORw0KGgo"), "{url}");
    assert!(image_data_url(b"<svg/>").is_none());
}

#[test]
fn only_http_and_https_urls_are_fetched() {
    assert!(remote_image_url_ok("https://example.com/a.png"));
    assert!(remote_image_url_ok("http://example.com/a.png"));
    assert!(remote_image_url_ok("  HTTPS://example.com/a.png"));
    for bad in [
        "file:///C:/Windows/win.ini",
        "ftp://example.com/a.png",
        "data:image/png;base64,AAAA",
        "javascript:alert(1)",
        "recall-image:0123456789abcdef0123456789abcdef.png",
        "//example.com/a.png",
        "images/a.png",
        "",
    ] {
        assert!(!remote_image_url_ok(bad), "{bad}");
    }
}

#[test]
fn csp_and_capabilities_are_unchanged() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let conf: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("tauri.conf.json")).unwrap()).unwrap();
    let csp = conf["app"]["security"]["csp"].as_str().expect("CSP is a string");
    let img_src = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("img-src"))
        .expect("img-src directive");
    assert_eq!(img_src, "img-src 'self' data:", "Req 9.10: no remote, asset or wildcard sources");
    for forbidden in ["http:", "https:", "asset:", "*"] {
        assert!(!img_src.contains(forbidden), "{img_src}");
    }

    let caps = std::fs::read_to_string(root.join("capabilities").join("default.json")).unwrap();
    let caps: serde_json::Value = serde_json::from_str(&caps).unwrap();
    let perms = caps["permissions"].as_array().expect("permissions list");
    for p in perms {
        let id = p.as_str().map(str::to_string).unwrap_or_else(|| p["identifier"].as_str().unwrap_or("").to_string());
        assert!(!id.contains("asset") && !id.starts_with("fs:"), "unexpected permission {id}");
    }
    assert!(conf["app"]["security"]["assetProtocol"]["enable"].as_bool() != Some(true));
}

#[test]
fn sources_have_no_double_encoded_text() {
    // UTF-8 text read as Windows-1252 and saved again: an ellipsis or a middle dot turns into
    // two or three junk characters. Two such strings reached the UI before this test existed.
    let markers = ["\u{e2}\u{20ac}", "\u{c2}\u{b7}", "\u{c3}\u{a2}\u{e2}"];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut bad = Vec::new();
    let mut dirs = vec![root.join("src"), root.join("../src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if matches!(path.extension().and_then(|e| e.to_str()), Some("rs" | "ts" | "tsx" | "css")) {
                let text = std::fs::read_to_string(&path).unwrap();
                for (n, line) in text.lines().enumerate() {
                    if markers.iter().any(|m| line.contains(m)) && !line.contains("let markers") {
                        bad.push(format!("{}:{}", path.display(), n + 1));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "double-encoded text in: {bad:?}");
}
