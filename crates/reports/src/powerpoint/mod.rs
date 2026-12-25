//! PowerPoint files: reading one into slides, and patching changed texts into the original.

pub mod color;
pub mod looks;
pub mod model;
pub mod patch;
pub mod presentation;
pub mod slide;
pub mod text;

#[cfg(test)]
pub mod test_files;
