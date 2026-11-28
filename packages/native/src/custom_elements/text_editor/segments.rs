//! Long lines are laid out in segments, so a frame or an edit shapes a few
//! kilobytes of a line rather than all of it. Each segment starts a new
//! screen row.

use unicode_segmentation::GraphemeCursor;

/// A line longer than this many bytes is cut into segments.
pub const LONG_LINE: usize = 8 * 1024;
/// About how long a segment is.
const SEGMENT: usize = 2 * 1024;
/// How far past `SEGMENT` a cut looks for whitespace.
const SLACK: usize = 256;

/// Where each segment of `line` (without its line break) ends, relative to
/// its start. The last end is `line.len()`; a short line is one segment.
///
/// A cut goes after the first space or tab in `SLACK` bytes past `SEGMENT`,
/// where wrapping would break too, else at the first grapheme boundary.
pub fn segment_ends(line: &str) -> Vec<usize> {
    if line.len() <= LONG_LINE {
        return vec![line.len()];
    }
    let bytes = line.as_bytes();
    let mut ends = Vec::with_capacity(line.len() / SEGMENT + 1);
    let mut start = 0;
    while line.len() - start > SEGMENT + SLACK {
        let from = start + SEGMENT;
        let cut = match bytes[from..from + SLACK]
            .iter()
            .position(|byte| matches!(byte, b' ' | b'\t'))
        {
            Some(index) => from + index + 1,
            None => grapheme_boundary_from(line, from),
        };
        ends.push(cut);
        start = cut;
    }
    ends.push(line.len());
    ends
}

/// The first grapheme boundary at or after `offset`.
fn grapheme_boundary_from(text: &str, mut offset: usize) -> usize {
    while !text.is_char_boundary(offset) {
        offset += 1;
    }
    let mut cursor = GraphemeCursor::new(offset, text.len(), true);
    match cursor.is_boundary(text, 0) {
        Ok(true) => offset,
        _ => cursor
            .next_boundary(text, 0)
            .ok()
            .flatten()
            .unwrap_or(text.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_segmentation::UnicodeSegmentation;

    #[test]
    fn a_short_line_is_one_segment() {
        assert_eq!(segment_ends(""), [0]);
        assert_eq!(segment_ends(&"x".repeat(LONG_LINE)), [LONG_LINE]);
    }

    #[test]
    fn a_long_line_is_cut_after_whitespace_near_each_segment() {
        let line = "word ".repeat(4_000);
        let ends = segment_ends(&line);
        assert_eq!(*ends.last().unwrap(), line.len());
        let mut start = 0;
        for &end in &ends[..ends.len() - 1] {
            assert_eq!(&line[end - 1..end], " ");
            assert!((SEGMENT..=SEGMENT + SLACK).contains(&(end - start)));
            start = end;
        }
    }

    #[test]
    fn without_whitespace_cuts_fall_on_grapheme_boundaries() {
        // Flags are two code points each; a cut must not split one.
        let line = "🇹🇷".repeat(2_000);
        let boundaries: Vec<usize> = line.grapheme_indices(true).map(|(index, _)| index).collect();
        let ends = segment_ends(&line);
        assert!(ends.len() > 1);
        for &end in &ends[..ends.len() - 1] {
            assert!(boundaries.binary_search(&end).is_ok(), "cut at {end}");
        }
        assert_eq!(*ends.last().unwrap(), line.len());
    }
}
