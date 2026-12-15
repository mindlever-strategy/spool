//! HTML to Markdown conversion: sanitize, strip AI-tool chrome, convert, fall back to plain text.

pub mod strip;
pub use strip::{map_image_refs, strip_image_refs};
pub mod escape;
pub mod convert;
pub mod tables;
pub mod chrome;
pub mod fallback;
pub use fallback::{capture_text, ConvertedText};
#[cfg(test)]
mod strip_tests;
#[cfg(test)]
mod escape_tests;
#[cfg(test)]
mod convert_tests;
#[cfg(test)]
mod determinism_tests;
#[cfg(test)]
mod tables_prop_cols;
#[cfg(test)]
mod tables_prop_roundtrip;
#[cfg(test)]
mod tables_tests;
#[cfg(test)]
mod chrome_tests;
#[cfg(test)]
mod fallback_tests;
#[cfg(test)]
mod fixtures;
