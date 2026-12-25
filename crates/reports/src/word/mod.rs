//! Word files: reading one into blocks, and patching changed blocks into the original.

pub mod blocks;
pub mod document;
pub mod package;
pub mod patch;
pub mod styles;
pub mod template;
mod xml;

#[cfg(test)]
pub mod test_files;

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WordError {
    /// Broken, encrypted, or no Word document at all.
    #[error("The file is no Word document the server can read")]
    Unreadable,
    #[error("The document is larger than the server reads")]
    TooLarge,
    /// The blocks sent can't come from this document.
    #[error("The blocks don't fit the document")]
    Misfit,
}
