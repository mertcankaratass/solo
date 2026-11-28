//! An editor's text and the edits applied to it.
//!
//! Offsets are UTF-8 byte offsets on char boundaries. JS sees UTF-16 offsets;
//! convert at the boundary with `offset_to_utf16` / `offset_from_utf16`.

use std::borrow::Cow;
use std::fmt;
use std::ops::{Add, Range, Sub};

use super::fenwick::Fenwick;
use super::revision::Change;

/// A replacement of `range` with `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
        }
    }

    pub fn change(&self) -> Change {
        Change {
            start: self.range.start,
            old_len: self.range.len(),
            new_len: self.text.len(),
        }
    }
}

/// A block above this many bytes splits, unless it is a single line.
const MAX_BLOCK: usize = 8 * 1024;
/// Where a split cuts: the first line end past this many bytes.
const TARGET_BLOCK: usize = 4 * 1024;
/// A block left below this many bytes by an edit joins a neighbour.
const MIN_BLOCK: usize = 1024;

/// The text in blocks of whole lines, with a Fenwick tree over each block's
/// size, so finding an offset, a line or a UTF-16 position takes O(log n)
/// plus a scan of one block.
///
/// Every block but the last ends with `\n`, so a line never spans two
/// blocks. Only an empty text has an empty block.
#[derive(Debug, Clone)]
pub struct TextStorage {
    blocks: Vec<String>,
    tree: Fenwick<Summary>,
}

impl Default for TextStorage {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl PartialEq<str> for TextStorage {
    fn eq(&self, other: &str) -> bool {
        let mut rest = other.as_bytes();
        self.len() == other.len()
            && self.chunks().all(|chunk| {
                let (head, tail) = rest.split_at(chunk.len());
                rest = tail;
                head == chunk.as_bytes()
            })
    }
}

impl fmt::Display for TextStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.chunks().try_for_each(|chunk| f.write_str(chunk))
    }
}

impl TextStorage {
    pub fn new(text: String) -> Self {
        let blocks = split_blocks(text);
        let tree = Fenwick::build(blocks.iter().map(|block| Summary::of(block)));
        Self { blocks, tree }
    }

    /// The text, a block at a time.
    pub fn chunks(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.blocks.iter().map(String::as_str)
    }

    fn total(&self) -> Summary {
        self.tree.total()
    }

    pub fn len(&self) -> usize {
        self.total().bytes
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn utf16_len(&self) -> usize {
        self.total().utf16
    }

    pub fn line_count(&self) -> usize {
        self.total().newlines + 1
    }

    /// The block holding `offset`, and the size of the blocks before it. An
    /// offset at a block boundary belongs to the block it starts; the end of
    /// the text belongs to the last block.
    fn locate(&self, offset: usize) -> (usize, Summary) {
        let (index, before) = self.tree.search(|sum| sum.bytes <= offset);
        if index < self.blocks.len() {
            return (index, before);
        }
        let last = self.blocks.len() - 1;
        (last, self.tree.prefix(last))
    }

    fn is_char_boundary(&self, offset: usize) -> bool {
        let (index, before) = self.locate(offset);
        self.blocks[index].is_char_boundary(offset - before.bytes)
    }

    /// The text in `range`, borrowed when it lies in one block.
    pub fn slice(&self, range: Range<usize>) -> Cow<'_, str> {
        let (index, before) = self.locate(range.start);
        let local = range.start - before.bytes..range.end - before.bytes;
        if let Some(text) = self.blocks[index].get(local.clone()) {
            return Cow::Borrowed(text);
        }
        let mut text = String::with_capacity(range.len());
        let mut start = local.start;
        let mut remaining = range.len();
        for block in &self.blocks[index..] {
            let taken = (block.len() - start).min(remaining);
            text.push_str(&block[start..start + taken]);
            remaining -= taken;
            start = 0;
            if remaining == 0 {
                break;
            }
        }
        Cow::Owned(text)
    }

    /// Apply `edit` and return the edit that undoes it.
    pub fn apply(&mut self, edit: &Edit) -> Edit {
        let removed = self.slice(edit.range.clone()).into_owned();
        let (first, before) = self.locate(edit.range.start);
        let last = if edit.range.is_empty() {
            first
        } else {
            self.locate(edit.range.end - 1).0
        };
        let (mut start, mut end) = (first, last + 1);
        let mut text = String::new();
        for block in &mut self.blocks[start..end] {
            text.push_str(&std::mem::take(block));
        }
        let local = edit.range.start - before.bytes..edit.range.end - before.bytes;
        text.replace_range(local, &edit.text);
        // A deleted newline joins the following block's first line.
        while end < self.blocks.len() && !text.ends_with('\n') {
            text.push_str(&std::mem::take(&mut self.blocks[end]));
            end += 1;
        }
        if text.len() < MIN_BLOCK {
            if end < self.blocks.len() {
                text.push_str(&std::mem::take(&mut self.blocks[end]));
                end += 1;
            } else if start > 0 {
                start -= 1;
                text.insert_str(0, &std::mem::take(&mut self.blocks[start]));
            }
        }
        let old: Vec<Summary> = (start..end).map(|index| self.tree.get(index)).collect();
        let pieces = split_blocks(text);
        if pieces.len() == old.len() {
            for (offset, (piece, old)) in pieces.into_iter().zip(old).enumerate() {
                self.tree.update(start + offset, old, Summary::of(&piece));
                self.blocks[start + offset] = piece;
            }
        } else {
            self.blocks.splice(start..end, pieces);
            self.tree = Fenwick::build(self.blocks.iter().map(|block| Summary::of(block)));
        }
        Edit::new(edit.range.start..edit.range.start + edit.text.len(), removed)
    }

    /// The largest char boundary at or below `offset`, within the text.
    pub fn clamp(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        let (index, before) = self.locate(offset);
        let block = &self.blocks[index];
        let mut local = offset - before.bytes;
        while !block.is_char_boundary(local) {
            local -= 1;
        }
        before.bytes + local
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        let (index, before) = self.locate(offset);
        let block = &self.blocks[index];
        let local = offset - before.bytes;
        let summary = self.tree.get(index);
        if summary.is_ascii() {
            before.utf16 + local
        } else if local <= block.len() / 2 {
            before.utf16 + utf16_len(&block[..local])
        } else {
            before.utf16 + summary.utf16 - utf16_len(&block[local..])
        }
    }

    /// `edit`, not yet applied, in UTF-16 code units.
    pub fn utf16_change(&self, edit: &Edit) -> Change {
        let start = self.offset_to_utf16(edit.range.start);
        Change {
            start,
            old_len: self.offset_to_utf16(edit.range.end) - start,
            new_len: utf16_len(&edit.text),
        }
    }

    /// The byte offset of a UTF-16 offset. One inside a surrogate pair, or
    /// past the end, lands on the next char boundary.
    pub fn offset_from_utf16(&self, offset: usize) -> usize {
        self.offset_from_utf16_after(&mut None, offset)
    }

    /// `offset_from_utf16` for each of `offsets`. Ascending offsets continue
    /// from where the previous one was found, rather than searching and
    /// scanning their block again.
    pub fn offsets_from_utf16(&self, offsets: &[usize]) -> Vec<usize> {
        let mut cursor = None;
        offsets
            .iter()
            .map(|&offset| self.offset_from_utf16_after(&mut cursor, offset))
            .collect()
    }

    /// `offset_from_utf16`, scanning on from `cursor` when the offset is
    /// past it in its block, and leaving `cursor` at the offset.
    fn offset_from_utf16_after(&self, cursor: &mut Option<Utf16Cursor>, offset: usize) -> usize {
        if offset >= self.utf16_len() {
            return self.len();
        }
        let reusable = cursor.as_ref().is_some_and(|cursor| {
            cursor.utf16 <= offset && offset < cursor.block_start.utf16 + cursor.block.utf16
        });
        if !reusable {
            let (index, before) = self.tree.search(|sum| sum.utf16 <= offset);
            *cursor = Some(Utf16Cursor {
                index,
                block_start: before,
                block: self.tree.get(index),
                bytes: before.bytes,
                utf16: before.utf16,
            });
        }
        let cursor = cursor.as_mut().expect("set above");
        if cursor.block.is_ascii() {
            return cursor.block_start.bytes + offset - cursor.block_start.utf16;
        }
        let local = cursor.bytes - cursor.block_start.bytes;
        for character in self.blocks[cursor.index][local..].chars() {
            if cursor.utf16 >= offset {
                break;
            }
            cursor.utf16 += character.len_utf16();
            cursor.bytes += character.len_utf8();
        }
        cursor.bytes
    }

    /// The one edit that turns this text into `text`: everything between the
    /// longest common prefix and suffix. `None` when they are equal.
    pub fn diff(&self, text: &str) -> Option<Edit> {
        let len = self.len();
        let new = text.as_bytes();
        let mut prefix = 0;
        for block in self.chunks() {
            let same = common_len(block.bytes(), new[prefix..].iter().copied());
            prefix += same;
            if same < block.len() {
                break;
            }
        }
        if prefix == len && prefix == new.len() {
            return None;
        }
        prefix = self.clamp(prefix);
        let limit = len.min(new.len()) - prefix;
        let mut suffix = 0;
        for block in self.chunks().rev() {
            let new_end = new.len() - suffix;
            let same = common_len(block.bytes().rev(), new[..new_end].iter().rev().copied())
                .min(limit - suffix);
            suffix += same;
            if same < block.len() || suffix == limit {
                break;
            }
        }
        while !self.is_char_boundary(len - suffix) {
            suffix -= 1;
        }
        Some(Edit::new(
            prefix..len - suffix,
            &text[prefix..new.len() - suffix],
        ))
    }

    /// The line holding `offset`, counted from 0.
    pub fn line_of(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        let (index, before) = self.locate(offset);
        let block = &self.blocks[index];
        let local = offset - before.bytes;
        let newlines = self.tree.get(index).newlines;
        // Counted from the nearer end; a block of one line holds no newline
        // before any offset in it.
        let in_block = if newlines == usize::from(block.ends_with('\n')) {
            0
        } else if local <= block.len() / 2 {
            count_newlines(&block[..local])
        } else {
            newlines - count_newlines(&block[local..])
        };
        before.newlines + in_block
    }

    /// Where `line` starts; past the last line, the end of the text.
    pub fn line_start(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        if line >= self.line_count() {
            return self.len();
        }
        let (index, before) = self.tree.search(|sum| sum.newlines < line);
        before.bytes + self.nth_newline(index, line - before.newlines - 1) + 1
    }

    /// Where block `index`'s `nth` newline is, searched from the nearer end.
    fn nth_newline(&self, index: usize, nth: usize) -> usize {
        let block = &self.blocks[index];
        let newlines = self.tree.get(index).newlines;
        let found = if nth < newlines / 2 {
            block.match_indices('\n').nth(nth)
        } else {
            block.rmatch_indices('\n').nth(newlines - 1 - nth)
        };
        found
            .map(|(at, _)| at)
            .expect("the block holds the line's newline")
    }

    /// `line`'s text with its newline, if it has one, and where it starts.
    pub fn line_with_newline(&self, line: usize) -> (usize, &str) {
        let start = self.line_start(line);
        let (index, before) = self.locate(start);
        let block = &self.blocks[index];
        let local = start - before.bytes;
        // An unterminated last line ends with the block; the newline search
        // runs from the nearer end, so a block's last line is found at once.
        let line_in_block = line - before.newlines;
        let newlines = self.tree.get(index).newlines;
        let end = if line_in_block >= newlines {
            block.len()
        } else {
            self.nth_newline(index, line_in_block) + 1
        };
        (start, &block[local..end])
    }

    /// The byte range of the line holding `offset`, without its newline.
    pub fn line_range_at(&self, offset: usize) -> Range<usize> {
        let (start, text) = self.line_with_newline(self.line_of(offset));
        start..start + text.strip_suffix('\n').unwrap_or(text).len()
    }
}

/// How many leading items `a` and `b` share.
fn common_len(a: impl Iterator<Item = u8>, b: impl Iterator<Item = u8>) -> usize {
    a.zip(b).take_while(|(a, b)| a == b).count()
}

fn count_newlines(text: &str) -> usize {
    text.bytes().filter(|&byte| byte == b'\n').count()
}

/// UTF-16 code units in `text`: one per char, two for a 4-byte char.
fn utf16_len(text: &str) -> usize {
    text.bytes()
        .map(|byte| usize::from(byte & 0xC0 != 0x80) + usize::from(byte >= 0xF0))
        .sum()
}

/// Cut `text` into blocks of whole lines: each piece ends at the first line
/// end past `TARGET_BLOCK`, or earlier when that line would make it larger
/// than `MAX_BLOCK`. A line longer than that is a block of its own.
fn split_blocks(text: String) -> Vec<String> {
    if text.len() <= MAX_BLOCK {
        return vec![text];
    }
    let bytes = text.as_bytes();
    let line_end = |from: usize| {
        bytes[from..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|at| from + at + 1)
    };
    let mut ends = Vec::with_capacity(text.len() / TARGET_BLOCK + 1);
    let mut start = 0;
    while text.len() - start > MAX_BLOCK {
        let after = line_end(start + TARGET_BLOCK);
        let end = match after {
            Some(end) if end - start <= MAX_BLOCK => end,
            _ => match bytes[start..start + TARGET_BLOCK]
                .iter()
                .rposition(|&byte| byte == b'\n')
            {
                Some(at) => start + at + 1,
                None => after.unwrap_or(text.len()),
            },
        };
        ends.push(end);
        start = end;
    }
    if start < text.len() {
        ends.push(text.len());
    }
    // One long line stays one block, without a copy.
    if ends.len() == 1 {
        return vec![text];
    }
    let mut start = 0;
    ends.into_iter()
        .map(|end| {
            let block = text[start..end].to_string();
            start = end;
            block
        })
        .collect()
}

/// A position in block `index`, on a char boundary, for converting ascending
/// UTF-16 offsets in one pass.
struct Utf16Cursor {
    index: usize,
    block_start: Summary,
    block: Summary,
    bytes: usize,
    utf16: usize,
}

/// A block's size in bytes, UTF-16 code units and newlines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Summary {
    bytes: usize,
    utf16: usize,
    newlines: usize,
}

impl Summary {
    /// Whether the text is ASCII: one UTF-16 unit per byte holds only then.
    fn is_ascii(self) -> bool {
        self.utf16 == self.bytes
    }

    fn of(text: &str) -> Self {
        Self {
            bytes: text.len(),
            utf16: utf16_len(text),
            newlines: count_newlines(text),
        }
    }
}

impl Add for Summary {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            bytes: self.bytes + other.bytes,
            utf16: self.utf16 + other.utf16,
            newlines: self.newlines + other.newlines,
        }
    }
}

impl Sub for Summary {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self {
            bytes: self.bytes - other.bytes,
            utf16: self.utf16 - other.utf16,
            newlines: self.newlines - other.newlines,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_returns_the_inverse_edit() {
        let mut storage = TextStorage::new("select 1".into());
        let inverse = storage.apply(&Edit::new(7..8, "42"));
        assert_eq!(storage.to_string(), "select 42");
        assert_eq!(inverse, Edit::new(7..9, "1"));
        storage.apply(&inverse);
        assert_eq!(storage.to_string(), "select 1");
    }

    #[test]
    fn utf16_offsets_count_surrogate_pairs() {
        let storage = TextStorage::new("é🙂x".into());
        assert_eq!(storage.utf16_len(), 4);
        assert_eq!(storage.offset_to_utf16("é🙂".len()), 3);
        assert_eq!(storage.offset_from_utf16(3), "é🙂".len());
        assert_eq!(storage.offset_from_utf16(2), "é🙂".len(), "inside a pair");
        assert_eq!(storage.offset_from_utf16(99), storage.len());
    }

    #[test]
    fn utf16_offsets_convert_in_one_pass() {
        let storage = TextStorage::new("é🙂x".into());
        let offsets = [0, 1, 2, 3, 4, 9];
        let one_by_one: Vec<_> = offsets.iter().map(|&o| storage.offset_from_utf16(o)).collect();
        assert_eq!(storage.offsets_from_utf16(&offsets), one_by_one);
        assert_eq!(one_by_one, [0, 2, 6, 6, 7, 7]);
    }

    #[test]
    fn utf16_change_counts_code_units() {
        let storage = TextStorage::new("a🙂b".into());
        let edit = Edit::new(1..5, "é");
        assert_eq!(
            storage.utf16_change(&edit),
            Change {
                start: 1,
                old_len: 2,
                new_len: 1
            }
        );
    }

    #[test]
    fn diff_replaces_only_what_changed() {
        let diff = |old: &str, new: &str| TextStorage::new(old.into()).diff(new);
        assert_eq!(diff("select 1", "select 1"), None);
        assert_eq!(diff("select 1", "select 12"), Some(Edit::new(8..8, "2")));
        assert_eq!(diff("select 1", "elect 1"), Some(Edit::new(0..1, "")));
        assert_eq!(diff("aaa", "aa"), Some(Edit::new(2..3, "")));
        assert_eq!(diff("abc", "xyz"), Some(Edit::new(0..3, "xyz")));
        // Shared bytes inside one char do not split it.
        assert_eq!(diff("é", "è"), Some(Edit::new(0..2, "è")));
        assert_eq!(diff("a🙂", "a😀"), Some(Edit::new(1..5, "😀")));
        assert_eq!(diff("🙂b", "😀b"), Some(Edit::new(0..4, "😀")));
        for (old, new) in [("x🙂y", "x😀y"), ("", "abc"), ("abc", ""), ("abab", "ab")] {
            let mut storage = TextStorage::new(old.into());
            let edit = storage.diff(new).unwrap();
            storage.apply(&edit);
            assert_eq!(storage.to_string(), new);
        }
    }

    #[test]
    fn clamp_lands_on_a_char_boundary() {
        let storage = TextStorage::new("é".into());
        assert_eq!(storage.clamp(1), 0);
        assert_eq!(storage.clamp(9), 2);
    }

    #[test]
    fn line_range_excludes_the_newline() {
        let storage = TextStorage::new("ab\ncd\n".into());
        assert_eq!(storage.line_range_at(1), 0..2);
        assert_eq!(storage.line_range_at(3), 3..5);
        assert_eq!(storage.line_range_at(6), 6..6);
    }

    /// Every block but the last ends a line; only an empty text has an
    /// empty block; a block above `MAX_BLOCK` is one line.
    fn assert_blocks_valid(storage: &TextStorage) {
        let last = storage.blocks.len() - 1;
        for (index, block) in storage.blocks.iter().enumerate() {
            if index < last {
                assert!(block.ends_with('\n'), "block {index} ends mid-line");
            }
            assert!(!block.is_empty() || storage.blocks.len() == 1, "empty block {index}");
            if block.len() > MAX_BLOCK {
                assert!(
                    count_newlines(block.strip_suffix('\n').unwrap_or(block)) == 0,
                    "block {index} is {} bytes and holds several lines",
                    block.len()
                );
            }
        }
        let summaries: Vec<_> = storage.blocks.iter().map(|block| Summary::of(block)).collect();
        for index in 0..summaries.len() {
            assert_eq!(storage.tree.get(index), summaries[index], "tree entry {index}");
        }
    }

    /// A small xorshift generator, so the test needs no dependency and
    /// replays the same edits every run.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, limit: usize) -> usize {
            (self.next() % limit.max(1) as u64) as usize
        }
    }

    fn floor_boundary(text: &str, mut offset: usize) -> usize {
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    fn random_text(rng: &mut Rng, len: usize) -> String {
        const PIECES: [&str; 8] = ["select ", "x", "\n", "é", "🙂", "\r\n", "abcdefgh", "\n\n"];
        let mut text = String::new();
        while text.len() < len {
            text.push_str(PIECES[rng.below(PIECES.len())]);
        }
        text
    }

    /// Line, UTF-16 and slice queries at random offsets agree with
    /// `reference`.
    fn assert_queries_match(storage: &TextStorage, reference: &str, rng: &mut Rng) {
        assert_eq!(storage.len(), reference.len());
        assert_eq!(storage.utf16_len(), reference.encode_utf16().count());
        assert_eq!(storage.line_count(), reference.split('\n').count());
        for _ in 0..8 {
            let offset = rng.below(reference.len() + 1);
            let boundary = floor_boundary(&reference, offset);
            assert_eq!(storage.clamp(offset), boundary, "clamp {offset}");
            let line = reference[..boundary].matches('\n').count();
            assert_eq!(storage.line_of(boundary), line, "line_of {boundary}");
            let line_start = reference[..boundary].rfind('\n').map_or(0, |at| at + 1);
            assert_eq!(storage.line_start(line), line_start, "line_start {line}");
            let line_end = reference[boundary..]
                .find('\n')
                .map_or(reference.len(), |at| boundary + at);
            assert_eq!(storage.line_range_at(boundary), line_start..line_end);
            let utf16 = reference[..boundary].encode_utf16().count();
            assert_eq!(storage.offset_to_utf16(boundary), utf16, "to utf16 {boundary}");
            assert_eq!(storage.offset_from_utf16(utf16), boundary, "from utf16 {utf16}");
            let other = floor_boundary(&reference, rng.below(reference.len() + 1));
            let range = boundary.min(other)..boundary.max(other);
            assert_eq!(storage.slice(range.clone()), &reference[range]);
        }
        // Ascending UTF-16 offsets, some inside surrogate pairs or repeated,
        // convert in one pass as they do one at a time.
        let utf16_len = storage.utf16_len();
        let mut offsets: Vec<usize> = (0..64).map(|_| rng.below(utf16_len + 2)).collect();
        offsets.sort();
        let one_by_one: Vec<_> = offsets.iter().map(|&offset| storage.offset_from_utf16(offset)).collect();
        assert_eq!(storage.offsets_from_utf16(&offsets), one_by_one);
    }

    #[test]
    fn queries_on_long_lines_match_a_plain_string() {
        let mut rng = Rng(7);
        let ascii = "{\"id\":1,\"name\":\"click\"},".repeat(4_000);
        let wide = "é🙂x".repeat(3_000);
        for reference in [
            ascii.clone(),
            format!("a\n{ascii}\nb\n"),
            format!("{wide}\n{ascii}"),
            format!("short\n{wide}"),
        ] {
            let storage = TextStorage::new(reference.clone());
            assert_blocks_valid(&storage);
            for _ in 0..40 {
                assert_queries_match(&storage, &reference, &mut rng);
            }
        }
    }

    #[test]
    fn random_edits_match_a_plain_string() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut reference = random_text(&mut rng, 30_000);
        let mut storage = TextStorage::new(reference.clone());
        for step in 0..600 {
            let start = floor_boundary(&reference, rng.below(reference.len() + 1));
            let span = if rng.below(4) == 0 { 12_000 } else { 40 };
            let end = floor_boundary(&reference, (start + rng.below(span)).min(reference.len()));
            let insert_len = match rng.below(5) {
                0 => 10_000,
                1 => 0,
                _ => 20,
            };
            let len = rng.below(insert_len + 1);
            let text = random_text(&mut rng, len);
            let edit = Edit::new(start..end, text.clone());
            let inverse = storage.apply(&edit);
            assert_eq!(inverse.text, &reference[start..end], "step {step}");
            reference.replace_range(start..end, &text);
            assert_eq!(storage.to_string(), reference, "step {step}");
            assert_blocks_valid(&storage);

            assert_queries_match(&storage, &reference, &mut rng);
        }
    }

    #[test]
    fn diff_matches_a_plain_string_across_blocks() {
        let mut rng = Rng(42);
        let old = random_text(&mut rng, 40_000);
        let storage = TextStorage::new(old.clone());
        assert!(storage.blocks.len() > 4);
        for _ in 0..50 {
            let start = floor_boundary(&old, rng.below(old.len() + 1));
            let end = floor_boundary(&old, (start + rng.below(9_000)).min(old.len()));
            let mut new = old.clone();
            let len = rng.below(30);
            new.replace_range(start..end, &random_text(&mut rng, len));
            let mut storage = storage.clone();
            match storage.diff(&new) {
                None => assert_eq!(old, new),
                Some(edit) => {
                    storage.apply(&edit);
                    assert_eq!(storage.to_string(), new);
                }
            }
        }
        assert_eq!(storage.diff(&old), None);
    }

    #[test]
    fn large_blocks_split_and_small_ones_merge() {
        let line = "insert into events values (1, 'click');\n";
        let mut storage = TextStorage::new(line.repeat(10));
        assert_eq!(storage.blocks.len(), 1);
        // Growing one block past MAX_BLOCK splits it at line ends.
        let at = storage.len();
        storage.apply(&Edit::new(at..at, line.repeat(500)));
        assert!(storage.blocks.len() >= 3, "{} blocks", storage.blocks.len());
        assert!(storage.blocks.iter().all(|block| block.len() <= MAX_BLOCK));
        assert_blocks_valid(&storage);
        // Emptying most of the text leaves no tiny blocks behind.
        let keep = line.len() * 3;
        storage.apply(&Edit::new(keep..storage.len(), ""));
        assert_eq!(storage.blocks.len(), 1);
        assert_eq!(storage.to_string(), line.repeat(3));
    }

    #[test]
    fn a_long_line_is_a_block_of_its_own() {
        let long = "x".repeat(9 * 1024);
        let text = format!("short\n{long}\nshort\n");
        let mut storage = TextStorage::new(text.clone());
        assert_blocks_valid(&storage);
        assert!(storage.blocks.iter().any(|block| block.len() > MAX_BLOCK));
        assert_eq!(storage.line_count(), 4);
        assert_eq!(storage.line_range_at(10), 6..6 + long.len());
        // Typing into the long line keeps it whole.
        storage.apply(&Edit::new(100..100, "y"));
        assert_blocks_valid(&storage);
        assert_eq!(storage.line_range_at(10), 6..7 + long.len());
        assert_eq!(storage.slice(0..text.len() + 1).len(), text.len() + 1);
    }
}
