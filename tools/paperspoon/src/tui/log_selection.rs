//! Text selection in log coordinates, independent of terminal size and scrolling.

use std::ops::Range;

use ratatui::text::Span;
use unicode_segmentation::UnicodeSegmentation;

use crate::operator_log::{LogBuffer, LogPosition};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct LogPoint {
    pub record: u64,
    pub column: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogSelection {
    start: LogPoint,
    end: LogPoint,
}

impl LogSelection {
    pub fn new(anchor: LogPoint, cursor: LogPoint) -> Self {
        Self {
            start: anchor.min(cursor),
            end: anchor.max(cursor),
        }
    }

    pub(super) fn bytes(self, record: u64, text: &str) -> Option<Range<usize>> {
        if !(self.start.record..=self.end.record).contains(&record) {
            return None;
        }
        let start = if self.start.record == record {
            grapheme_at(text, self.start.column).0
        } else {
            0
        };
        let end = if self.end.record == record {
            grapheme_at(text, self.end.column).1
        } else {
            text.len()
        };
        Some(start..end)
    }

    pub fn text(self, buffer: &LogBuffer) -> Result<String, &'static str> {
        use std::fmt::Write as _;

        const MAX_COPY_BYTES: usize = 64 * 1024;
        let mut text = String::new();
        let mut from = self.start.record;
        // Read in batches to keep the log lock short while workers are writing.
        while from <= self.end.record {
            let limit = (self.end.record - from).min(15) as usize + 1;
            let window = buffer.window(LogPosition::From(from), limit);
            if window.start_id != from || window.records.len() != limit {
                return Err("Selected log text is no longer in history");
            }
            for (index, entry) in window.records.iter().enumerate() {
                let id = from + index as u64;
                let range = self.bytes(id, &entry.message).expect("selected record id");
                let separator = if id == self.start.record { "" } else { "\n" };
                if text.len() + separator.len() + range.len() > MAX_COPY_BYTES {
                    return Err("Log selection exceeds 64 KiB. Select a smaller range.");
                }
                write!(text, "{separator}{}", &entry.message[range]).expect("write to String");
            }
            from += limit as u64;
        }
        if text.is_empty() {
            return Err("Select log text to copy");
        }
        Ok(text)
    }
}

/// Return the byte and display column at the start of the glyph intersecting the left edge.
pub(super) fn visible_start(text: &str, column: usize) -> (usize, usize) {
    let (start, _, left) = grapheme_at(text, column);
    (start, left)
}

fn grapheme_at(text: &str, column: usize) -> (usize, usize, usize) {
    let mut left = 0;
    for (start, glyph) in text.grapheme_indices(true) {
        let right = left + Span::raw(glyph).width();
        if column < right {
            return (start, start + glyph.len(), left);
        }
        left = right;
    }
    (text.len(), text.len(), left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator_log::Level;

    #[test]
    fn reverse_multiline_selection_copies_whole_graphemes_and_empty_rows() {
        let buffer = LogBuffer::new();
        for text in ["A🦀e\u{301}B", "", "応答 done"] {
            buffer.push_str(Level::Info, text);
        }
        let start = LogPoint {
            record: 0,
            column: 2,
        };
        let end = LogPoint {
            record: 2,
            column: 1,
        };
        assert_eq!(
            LogSelection::new(end, start).text(&buffer),
            Ok("🦀e\u{301}B\n\n応".into())
        );
        let accent = LogPoint {
            record: 0,
            column: 3,
        };
        assert_eq!(
            LogSelection::new(accent, accent).text(&buffer),
            Ok("e\u{301}".into())
        );
    }

    #[test]
    fn old_selection_is_rejected_after_eviction() {
        let buffer = LogBuffer::new();
        let original = LogPoint {
            record: 0,
            column: 0,
        };
        for _ in 0..5001 {
            buffer.push_str(Level::Info, "entry");
        }
        let end = LogPoint {
            record: 1,
            column: 2,
        };
        assert_eq!(
            LogSelection::new(original, end).text(&buffer),
            Err("Selected log text is no longer in history")
        );
    }
}
