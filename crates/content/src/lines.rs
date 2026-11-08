//! Positions in source files (ENG-DATA, Validation and invalid content): lines and columns
//! are 1-based, a column counts Unicode scalar values, CRLF and LF each end a line, and a
//! byte order mark is skipped.

use mudwright_core::Position;

/// Maps byte offsets in a source text to lines and columns.
#[derive(Debug, Clone)]
pub struct LineIndex {
    /// The byte offset where each line starts.
    starts: Vec<usize>,
    /// The length of a leading byte order mark, which no column counts.
    bom: usize,
}

impl LineIndex {
    /// The index of a source text.
    pub fn new(text: &str) -> Self {
        let bom = if text.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        let mut starts = vec![bom];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        Self { starts, bom }
    }

    /// The 1-based line and column of a byte offset.
    pub fn position(&self, text: &str, offset: usize) -> Position {
        let offset = offset.clamp(self.bom, text.len());
        let line = self.starts.partition_point(|&s| s <= offset).max(1);
        let start = self.starts[line - 1];
        let column = text
            .get(start..offset)
            .map_or(0, |s| s.trim_end_matches('\r').chars().count())
            + 1;
        Position::LineColumn {
            line: line as u32,
            column: column as u32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, offset: usize) -> (u32, u32) {
        match LineIndex::new(text).position(text, offset) {
            Position::LineColumn { line, column } => (line, column),
            Position::KeyPath(_) => unreachable!(),
        }
    }

    #[test]
    fn columns_count_scalar_values_and_lines_end_at_crlf_or_lf() {
        assert_eq!(at("abc", 0), (1, 1));
        assert_eq!(at("ab\ncd", 3), (2, 1));
        assert_eq!(at("ab\r\ncd", 5), (2, 2));
        // "ä" is two bytes, one column.
        let text = "äb = 1";
        assert_eq!(at(text, text.find('b').unwrap()), (1, 2));
        // A byte order mark is skipped.
        let text = "\u{feff}x = 1";
        assert_eq!(at(text, text.find('x').unwrap()), (1, 1));
    }
}
