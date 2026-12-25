//! A table row written on one line.

use crate::campaign::requirement_rows::document::Line;
use crate::campaign::requirement_rows::text::{trim, trim_start};

/// "| FR-1 | The player must… |" and "FR-1<TAB>The player must…": each cell and where it starts.
pub(in crate::campaign::requirement_rows) fn cells_of(
    line: &Line,
) -> Option<Vec<(Vec<u16>, usize)>> {
    let pipe = u16::from(b'|');
    let tab = u16::from(b'\t');
    let separator = if line.text.contains(&pipe) {
        pipe
    } else if line.text.contains(&tab) {
        tab
    } else {
        return None;
    };
    let mut cells = Vec::new();
    let mut at = 0;
    for part in line.text.split(|&u| u == separator) {
        let lead = part.len() - trim_start(part).len();
        let cell = trim(part);
        if !cell.is_empty() {
            cells.push((cell.to_vec(), line.text_start + at + lead));
        }
        at += part.len() + 1;
    }
    (cells.len() >= 2).then_some(cells)
}
