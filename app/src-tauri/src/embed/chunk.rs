//! Cutting a note into passages the model can read. The model reads about 512 tokens, so a long
//! note is split into runs of words; the first passage also carries the note's title, summary,
//! note and tags, which say what the whole note is about.

use crate::db::Item;

/// Words in one passage (about 170 word pieces: inside the model's 256).
pub const WORDS_PER_CHUNK: usize = 130;
/// Passages kept per note. A note longer than this is embedded from its start only.
pub const MAX_CHUNKS: usize = 20;

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split_whitespace()
}

/// The passages of an item. Empty when it has no text (an image-only item).
pub fn chunks(item: &Item) -> Vec<String> {
    let body = crate::markdown::strip_image_refs(&item.content);
    let mut head: Vec<&str> = Vec::new();
    for part in [item.title.as_str(), item.summary.as_str(), item.note.as_str(), item.tags.as_str()] {
        head.extend(words(part));
    }
    let body_words: Vec<&str> = words(&body).collect();
    if head.is_empty() && body_words.is_empty() {
        return Vec::new();
    }
    // The first passage: the head, then as much of the body as fits.
    let room = WORDS_PER_CHUNK.saturating_sub(head.len()).max(WORDS_PER_CHUNK / 3);
    let first_body = body_words.len().min(room);
    let mut out = vec![head.iter().chain(body_words[..first_body].iter()).copied().collect::<Vec<_>>().join(" ")];
    for run in body_words[first_body..].chunks(WORDS_PER_CHUNK) {
        if out.len() >= MAX_CHUNKS {
            break;
        }
        out.push(run.join(" "));
    }
    out
}

/// The first passage of a note that is not saved yet, built the way `chunks` builds it for a
/// saved one (title, note and tags first), so the two can be compared fairly.
pub fn passage_of(title: &str, note: &str, tags: &str, text: &str) -> String {
    let body = crate::markdown::strip_image_refs(text);
    let mut all: Vec<&str> = Vec::new();
    for part in [title, note, tags] {
        all.extend(words(part));
    }
    let head = all.len();
    let room = WORDS_PER_CHUNK.saturating_sub(head).max(WORDS_PER_CHUNK / 3);
    all.extend(words(&body).take(room));
    all.join(" ")
}
