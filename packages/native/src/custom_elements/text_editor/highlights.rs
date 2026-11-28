//! The app's highlights: sorted, non-overlapping byte ranges of the text, in
//! chunks whose spans are stored relative to the chunk's first span. An edit
//! moves the chunks after it by one add each and rebases only the spans it
//! lands among; replacing a range rebuilds only the chunks it touches.

use std::ops::Range;

use crate::syntax::HighlightSpan;

use super::revision::{rebase_offset, Bias, Change};

/// How many spans a chunk holds at most.
const CHUNK: usize = 256;

#[derive(Debug, Clone, Default)]
pub struct Highlights {
    chunks: Vec<Chunk>,
}

/// Spans relative to `base`, where the first of them starts. Never empty.
#[derive(Debug, Clone)]
struct Chunk {
    base: usize,
    spans: Vec<HighlightSpan>,
}

impl Chunk {
    fn start(&self) -> usize {
        self.base
    }

    fn end(&self) -> usize {
        self.base + self.spans[self.spans.len() - 1].range.end
    }

    fn absolute(&self) -> impl Iterator<Item = HighlightSpan> + '_ {
        self.spans.iter().map(|span| HighlightSpan {
            range: self.base + span.range.start..self.base + span.range.end,
            kind: span.kind,
        })
    }
}

/// Cut sorted absolute `spans` into chunks.
fn chunked(spans: Vec<HighlightSpan>) -> Vec<Chunk> {
    spans
        .chunks(CHUNK)
        .map(|spans| {
            let base = spans[0].range.start;
            Chunk {
                base,
                spans: spans
                    .iter()
                    .map(|span| HighlightSpan {
                        range: span.range.start - base..span.range.end - base,
                        kind: span.kind,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Move a highlight `range` across `change`, as text attributes move: text
/// inserted inside it joins it, text inserted at either edge stays outside,
/// and replaced text is cut out.
pub fn rebase_highlight(range: Range<usize>, rebase: impl Fn(usize, Bias) -> usize) -> Range<usize> {
    rebase(range.start, Bias::After)..rebase(range.end, Bias::Before)
}

impl Highlights {
    /// The first chunk that ends after `offset`.
    fn first_ending_after(&self, offset: usize) -> usize {
        self.chunks.partition_point(|chunk| chunk.end() <= offset)
    }

    /// Move the spans across `change`, dropping the ones it removed entirely.
    pub fn map(&mut self, change: Change) {
        let first = self.first_ending_after(change.start);
        let mut emptied = false;
        for chunk in &mut self.chunks[first..] {
            // Every offset at or past the replaced text moves by the same
            // amount, whatever its bias.
            if chunk.start() >= change.end() {
                chunk.base = chunk.base - change.old_len + change.new_len;
                continue;
            }
            let spans: Vec<_> = chunk
                .absolute()
                .map(|span| HighlightSpan {
                    range: rebase_highlight(span.range, |offset, bias| {
                        rebase_offset(offset, change, bias)
                    }),
                    kind: span.kind,
                })
                .filter(|span| !span.range.is_empty())
                .collect();
            match chunked(spans).pop() {
                Some(rebased) => *chunk = rebased,
                None => {
                    chunk.spans.clear();
                    emptied = true;
                }
            }
        }
        if emptied {
            self.chunks.retain(|chunk| !chunk.spans.is_empty());
        }
    }

    /// Replace the spans in `range` with `spans`, keeping the parts of spans
    /// that reach outside it. `spans` are sorted, non-empty and inside
    /// `range`.
    pub fn replace(&mut self, range: Range<usize>, spans: Vec<HighlightSpan>) {
        let first = self.first_ending_after(range.start);
        let last = first
            + self.chunks[first..].partition_point(|chunk| chunk.start() < range.end);
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for span in self.chunks[first..last].iter().flat_map(Chunk::absolute) {
            if span.range.end <= range.start {
                before.push(span);
            } else if span.range.start >= range.end {
                after.push(span);
            } else {
                if span.range.start < range.start {
                    before.push(HighlightSpan {
                        range: span.range.start..range.start,
                        kind: span.kind,
                    });
                }
                if range.end < span.range.end {
                    after.push(HighlightSpan {
                        range: range.end..span.range.end,
                        kind: span.kind,
                    });
                }
            }
        }
        before.extend(spans);
        before.extend(after);
        // Small neighbours join the rebuilt chunks, so ranged updates of a
        // line at a time do not leave a chunk per line.
        let mut start = first;
        let mut end = last;
        if start > 0 && self.chunks[start - 1].spans.len() < CHUNK / 2 {
            start -= 1;
            let mut spans: Vec<_> = self.chunks[start].absolute().collect();
            spans.append(&mut before);
            before = spans;
        }
        if end < self.chunks.len() && self.chunks[end].spans.len() < CHUNK / 2 {
            before.extend(self.chunks[end].absolute());
            end += 1;
        }
        self.chunks.splice(start..end, chunked(before));
    }

    /// The spans that overlap `range`, in order.
    pub fn overlapping(&self, range: Range<usize>) -> impl Iterator<Item = HighlightSpan> + '_ {
        self.chunks[self.first_ending_after(range.start)..]
            .iter()
            .take_while(move |chunk| chunk.start() < range.end)
            .flat_map(Chunk::absolute)
            .skip_while(move |span| span.range.end <= range.start)
            .take_while(move |span| span.range.start < range.end)
    }

    #[cfg(test)]
    fn to_vec(&self) -> Vec<HighlightSpan> {
        self.chunks.iter().flat_map(Chunk::absolute).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::HighlightKind;

    fn span(range: Range<usize>, kind: HighlightKind) -> HighlightSpan {
        HighlightSpan { range, kind }
    }

    fn keyword(range: Range<usize>) -> HighlightSpan {
        span(range, HighlightKind::Keyword)
    }

    fn string(range: Range<usize>) -> HighlightSpan {
        span(range, HighlightKind::String)
    }

    fn change(start: usize, old_len: usize, new_len: usize) -> Change {
        Change {
            start,
            old_len,
            new_len,
        }
    }

    #[test]
    fn edits_move_highlights_like_text_attributes() {
        let mapped = |change: Change| {
            let mut highlights = Highlights::default();
            highlights.replace(0..10, vec![keyword(2..5)]);
            highlights.map(change);
            highlights.to_vec()
        };
        // Insertions before, at either edge, inside and after.
        assert_eq!(mapped(change(0, 0, 3)), [keyword(5..8)]);
        assert_eq!(mapped(change(2, 0, 3)), [keyword(5..8)]);
        assert_eq!(mapped(change(5, 0, 3)), [keyword(2..5)]);
        assert_eq!(mapped(change(3, 0, 3)), [keyword(2..8)]);
        assert_eq!(mapped(change(6, 0, 3)), [keyword(2..5)]);
        // Deletions cut the span, and one covering it removes it.
        assert_eq!(mapped(change(1, 2, 0)), [keyword(1..3)]);
        assert_eq!(mapped(change(4, 3, 0)), [keyword(2..4)]);
        assert_eq!(mapped(change(1, 5, 0)), []);
    }

    #[test]
    fn replacing_a_range_keeps_the_parts_of_spans_outside_it() {
        let mut highlights = Highlights::default();
        highlights.replace(0..14, vec![keyword(0..4), string(6..8), keyword(10..14)]);
        highlights.replace(2..12, vec![string(3..5)]);
        assert_eq!(highlights.to_vec(), [keyword(0..2), string(3..5), keyword(12..14)]);

        let mut highlights = Highlights::default();
        highlights.replace(0..4, vec![keyword(0..4)]);
        highlights.replace(4..6, vec![]);
        assert_eq!(highlights.to_vec(), [keyword(0..4)]);
    }

    /// The plain-vector version the chunks must agree with.
    fn reference_map(spans: &mut Vec<HighlightSpan>, change: Change) {
        spans.retain_mut(|span| {
            span.range = rebase_highlight(span.range.clone(), |offset, bias| {
                rebase_offset(offset, change, bias)
            });
            !span.range.is_empty()
        });
    }

    fn reference_replace(spans: &mut Vec<HighlightSpan>, range: Range<usize>, added: &[HighlightSpan]) {
        let mut kept = Vec::new();
        for span in spans.drain(..) {
            if span.range.end <= range.start || span.range.start >= range.end {
                kept.push(span);
                continue;
            }
            for piece in [span.range.start..range.start, range.end..span.range.end] {
                if !piece.is_empty() {
                    kept.push(HighlightSpan {
                        range: piece,
                        kind: span.kind,
                    });
                }
            }
        }
        kept.extend_from_slice(added);
        kept.sort_by_key(|span| span.range.start);
        *spans = kept;
    }

    struct Rng(u64);

    impl Rng {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit.max(1) as u64) as usize
        }
    }

    /// Sorted, non-overlapping spans inside `range`.
    fn random_spans(rng: &mut Rng, range: Range<usize>) -> Vec<HighlightSpan> {
        let mut spans = Vec::new();
        let mut at = range.start;
        loop {
            at += rng.below(6);
            let end = at + 1 + rng.below(5);
            if end > range.end {
                return spans;
            }
            let kind = if rng.below(2) == 0 { HighlightKind::Keyword } else { HighlightKind::String };
            spans.push(span(at..end, kind));
            at = end;
        }
    }

    #[test]
    fn random_edits_and_replacements_match_a_plain_vector() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        let mut len = 20_000;
        let initial = random_spans(&mut rng, 0..len);
        assert!(initial.len() > CHUNK * 8);
        let mut highlights = Highlights::default();
        highlights.replace(0..len, initial.clone());
        let mut reference = initial;
        for step in 0..2_000 {
            if rng.below(3) == 0 {
                let start = rng.below(len + 1);
                let span = if rng.below(10) == 0 { 3_000 } else { 60 };
                let end = (start + rng.below(span)).min(len);
                let added = random_spans(&mut rng, start..end);
                highlights.replace(start..end, added.clone());
                reference_replace(&mut reference, start..end, &added);
            } else {
                let start = rng.below(len + 1);
                let span = if rng.below(20) == 0 { 2_000 } else { 8 };
                let old_len = rng.below(span).min(len - start);
                let new_len = rng.below(8);
                let change = change(start, old_len, new_len);
                highlights.map(change);
                reference_map(&mut reference, change);
                len = len - old_len + new_len;
            }
            assert_eq!(highlights.to_vec(), reference, "step {step}");
            let start = rng.below(len + 1);
            let range = start..(start + rng.below(200)).min(len);
            let expected: Vec<_> = reference
                .iter()
                .filter(|span| span.range.end > range.start && span.range.start < range.end)
                .cloned()
                .collect();
            let found: Vec<_> = highlights.overlapping(range.clone()).collect();
            assert_eq!(found, expected, "step {step}: overlapping {range:?}");
        }
        assert!(highlights.chunks.iter().all(|chunk| !chunk.spans.is_empty()));
    }
}
