//! Image store: PNG files in the `images` folder of the data folder, named by random hex.

use rand as _;

pub mod names;
pub use names::{
    delete_checked, is_valid_file_name, new_file_name, read_checked, write_atomic, ImageError,
    ImageFormatHint,
};
pub mod pixels;
pub use pixels::{prepare_image, PreparedImage};
#[cfg(test)]
mod names_tests;
#[cfg(test)]
mod pixels_tests;
