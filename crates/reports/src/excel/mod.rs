//! Excel files: reading a sheet into its cells, and patching changed cells into the original.

pub mod address;
pub mod calculate;
pub mod conditions;
pub mod formula;
pub mod frame;
pub mod functions;
pub mod model;
pub mod outdated;
pub mod patch;
pub mod prepared;
pub mod results;
pub mod sheets;
pub mod shown;
pub mod source;
pub mod styles;
pub mod template;
pub mod workbook;

#[cfg(test)]
pub mod test_files;

use crate::office::package::Part;

pub const NAMESPACE: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

const STYLES: Part = Part {
    kind: "styles",
    file: "styles",
    content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml",
};

const WORKSHEET: Part = Part {
    kind: "worksheet",
    file: "worksheets/sheet",
    content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml",
};
