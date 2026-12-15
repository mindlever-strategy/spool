//! A stand-in for the real model, for tests: no download, no ONNX. It knows a few groups of
//! words that mean the same thing ("charging", "pricing", "fee" are all "money"), so tests can
//! check that a question finds a note that shares no words with it.

use super::{rank, TextEmbedder, DIM};
use std::sync::atomic::{AtomicUsize, Ordering};

const SKIP: &[&str] = &[
    "the", "a", "an", "of", "for", "how", "do", "i", "am", "we", "you", "to", "is", "are", "was", "what", "did", "about",
    "in", "on", "and", "or", "with", "my", "our", "it", "that", "this",
];

const GROUPS: &[(&str, &[&str])] = &[
    (
        "money",
        &["charging", "charge", "charged", "price", "prices", "pricing", "cost", "costs", "fee", "fees", "pay", "paid", "payment", "subscription", "month", "monthly", "rupees", "dollars", "revenue"],
    ),
    ("people", &["customers", "customer", "clients", "client", "users", "user", "buyers", "buyer"]),
    ("pet", &["cat", "cats", "dog", "dogs", "puppy", "kitten", "pet", "pets"]),
    ("food", &["pasta", "pizza", "dinner", "lunch", "recipe", "cooking", "meal"]),
];

fn concept(word: &str) -> String {
    for (name, words) in GROUPS {
        if words.contains(&word) {
            return (*name).to_string();
        }
    }
    word.to_string()
}

fn slot(concept: &str) -> usize {
    // FNV-1a: stable across runs and platforms.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in concept.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    (h % DIM as u64) as usize
}

pub fn vector_of(text: &str) -> Vec<f32> {
    let mut v = vec![0.0f32; DIM];
    for w in text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if SKIP.contains(&w) {
            continue;
        }
        v[slot(&concept(w))] += 1.0;
    }
    rank::normalize(&mut v);
    v
}

#[derive(Default)]
pub struct FakeEmbedder {
    /// How many texts have been embedded, so tests can check that nothing was embedded needlessly.
    pub calls: AtomicUsize,
    pub fail: bool,
}

impl FakeEmbedder {
    pub fn failing() -> Self {
        Self { calls: AtomicUsize::new(0), fail: true }
    }
}

impl TextEmbedder for FakeEmbedder {
    fn model_id(&self) -> &str {
        "fake-1"
    }

    fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        if self.fail {
            return Err("the fake model failed".into());
        }
        self.calls.fetch_add(texts.len(), Ordering::SeqCst);
        Ok(texts.iter().map(|t| vector_of(t)).collect())
    }

    fn min_similarity(&self) -> f32 {
        0.2
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        if self.fail {
            return Err("the fake model failed".into());
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(vector_of(text))
    }
}
