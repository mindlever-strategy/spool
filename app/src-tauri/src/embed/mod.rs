//! Search by meaning. Each saved note is cut into passages, a small local model turns every
//! passage into a vector of numbers, and a question is matched to the passages whose vectors
//! point the same way. Nothing here leaves the PC: the model is downloaded once, then runs
//! offline.

pub mod app;
pub mod chunk;
pub mod model;
pub mod rank;
pub mod store;
#[cfg(test)]
pub mod fake;
#[cfg(test)]
mod tests;

/// Anything that can turn text into vectors. The app uses the ONNX model; tests use a fake.
pub trait TextEmbedder: Send + Sync {
    /// Names the model and its version. Vectors from different models must never be compared.
    fn model_id(&self) -> &str;
    /// Vectors for passages of saved notes, L2-normalised, one per text.
    fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String>;
    /// A vector for a question or search words, L2-normalised.
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String>;
    /// Notes less similar to a question than this are not offered as matches. Each model spreads
    /// its scores differently, so the model sets its own floor.
    fn min_similarity(&self) -> f32;
}

/// A new note at least this similar to a saved one is probably the same thing said again.
///
/// Measured with MiniLM on real notes: the same note reworded scores 0.91 to 0.98 (0.91 when only
/// one side carries tags), a different note about the same topic 0.50 to 0.64. 0.88 sits well
/// inside that gap. The model barely notices changed numbers (0.976 for new prices), so an
/// updated fact is also reported as "already saved": that is the wanted answer.
pub const NEAR_DUPLICATE: f32 = 0.88;

/// Length of every vector the model makes.
pub const DIM: usize = 384;
