//! Property test for `strip_image_refs`.

use super::strip::strip_image_refs;
use proptest::prelude::*;

#[derive(Debug, Clone)]
enum Piece {
    Words(Vec<String>),
    /// (alt style, target style)
    Image(u8, u8),
}

fn piece() -> impl Strategy<Value = Piece> {
    prop_oneof![
        proptest::collection::vec("[a-z]{1,8}", 1..5).prop_map(Piece::Words),
        (0u8..3, 0u8..4).prop_map(|(a, t)| Piece::Image(a, t)),
    ]
}

// Feature: rich-markdown-capture, Property 12: Stripping image references never leaves a path fragment searchable
// **Validates: Requirements 6.3**
proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn no_marker_survives_and_text_stays_in_order(
        pieces in proptest::collection::vec(piece(), 0..12),
        pad in "[ \t\n]{0,3}",
    ) {
        let mut input = String::new();
        let mut expected: Vec<String> = Vec::new();
        let mut markers: Vec<String> = Vec::new();
        for (n, p) in pieces.iter().enumerate() {
            match p {
                Piece::Words(ws) => {
                    input.push_str(&ws.join(" "));
                    expected.extend(ws.iter().cloned());
                }
                Piece::Image(a, t) => {
                    let m = format!("MK{n}Q");
                    markers.push(m.clone());
                    let alt = match a {
                        0 => format!("alt{m}"),
                        1 => format!("a [{m}] b"),
                        _ => String::new(),
                    };
                    let target = match t {
                        0 => format!("recall-image:{m}.png"),
                        1 => format!("https://e.com/{m}_(1).png"),
                        2 => format!("{m}.png \"title{m}\""),
                        _ => format!("C:\\dir\\{m}.png"),
                    };
                    input.push_str(&format!("![{alt}]({target})"));
                }
            }
            input.push(' ');
            input.push_str(&pad);
        }
        let out = strip_image_refs(&input);
        for m in &markers {
            prop_assert!(!out.contains(m.as_str()), "marker {} survived in {:?}", m, out);
        }
        prop_assert!(!out.contains("!["), "image opener survived in {:?}", out);
        let got: Vec<&str> = out.split_whitespace().collect();
        let want: Vec<&str> = expected.iter().map(String::as_str).collect();
        prop_assert_eq!(got, want);
    }
}
