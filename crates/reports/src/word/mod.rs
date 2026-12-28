//! Word files: reading one into blocks, and patching changed blocks into the original.

pub mod blocks;
pub mod document;
pub mod patch;
mod runs;
pub mod styles;
pub mod table;
pub mod template;

#[cfg(test)]
pub mod test_files;

use crate::office::package::Part;

const STYLES: Part = Part {
    kind: "styles",
    file: "styles",
    content_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml",
};
const THEME: Part = Part {
    kind: "theme",
    file: "theme",
    content_type: "application/vnd.openxmlformats-officedocument.theme+xml",
};
const NUMBERING: Part = Part {
    kind: "numbering",
    file: "numbering",
    content_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml",
};
const SETTINGS: Part = Part {
    kind: "settings",
    file: "settings",
    content_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml",
};
