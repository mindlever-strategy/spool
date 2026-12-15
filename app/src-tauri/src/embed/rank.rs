//! The arithmetic of search by meaning: vectors, similarity and merging two rankings.

use std::collections::HashMap;

/// Scales a vector to length 1, so similarity is a plain dot product. A zero vector stays zero.
pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

/// Similarity of two normalised vectors: 1 = same direction, 0 = unrelated, -1 = opposite.
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub fn to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// None when the bytes are not a whole number of f32s of the expected length.
pub fn from_blob(b: &[u8], dim: usize) -> Option<Vec<f32>> {
    if b.len() != dim * 4 {
        return None;
    }
    Some(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// Reciprocal rank fusion: merges rankings (best first) into one. An id near the top of any
/// list scores well, and one that appears in several lists scores best. `k` softens the weight
/// of the very first places; 60 is the usual value. Returns ids, best first; ties keep the
/// order in which the ids first appeared.
pub fn fuse(lists: &[Vec<i64>], k: f32) -> Vec<i64> {
    let mut score: HashMap<i64, f32> = HashMap::new();
    let mut first_seen: Vec<i64> = Vec::new();
    for list in lists {
        for (rank, id) in list.iter().enumerate() {
            if !score.contains_key(id) {
                first_seen.push(*id);
            }
            *score.entry(*id).or_insert(0.0) += 1.0 / (k + rank as f32 + 1.0);
        }
    }
    let mut ids = first_seen;
    ids.sort_by(|a, b| score[b].partial_cmp(&score[a]).unwrap_or(std::cmp::Ordering::Equal));
    ids
}
