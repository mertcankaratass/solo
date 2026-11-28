//! A count per item with prefix sums: how many segments each line is cut
//! into, and how many screen rows each segment takes. Lines and segments
//! are placed without laying out the ones above them.

use std::ops::Range;

use super::fenwick::Fenwick;

/// A count per item, with prefix sums.
#[derive(Debug, Clone)]
pub struct Counts {
    counts: Vec<usize>,
    tree: Fenwick<usize>,
}

impl Counts {
    /// At least one item, so every position maps to one.
    pub fn new(mut counts: Vec<usize>) -> Self {
        if counts.is_empty() {
            counts.push(1);
        }
        let tree = Fenwick::build(counts.iter().copied());
        Self { counts, tree }
    }

    pub fn len(&self) -> usize {
        self.counts.len()
    }

    pub fn total(&self) -> usize {
        self.tree.total()
    }

    pub fn get(&self, item: usize) -> usize {
        self.counts[item]
    }

    pub fn set(&mut self, item: usize, count: usize) {
        if self.counts[item] != count {
            self.tree.update(item, self.counts[item], count);
            self.counts[item] = count;
        }
    }

    /// Where `item` starts: the counts of every item before it.
    pub fn start_of(&self, item: usize) -> usize {
        self.tree.prefix(item)
    }

    /// The item holding position `at`, and where that item starts. A
    /// position past the end is in the last item.
    pub fn item_at(&self, at: usize) -> (usize, usize) {
        let (item, start) = self.tree.search(|sum| sum <= at);
        if item < self.counts.len() {
            return (item, start);
        }
        let last = self.counts.len() - 1;
        (last, self.start_of(last))
    }

    /// Replace `items` with items counting `counts`.
    pub fn splice(&mut self, items: Range<usize>, counts: Vec<usize>) {
        if counts.len() == items.len() {
            for (offset, count) in counts.into_iter().enumerate() {
                self.set(items.start + offset, count);
            }
        } else {
            self.counts.splice(items, counts);
            if self.counts.is_empty() {
                self.counts.push(1);
            }
            self.tree = Fenwick::build(self.counts.iter().copied());
        }
    }

    /// The counts of `items`, for keeping them across a splice.
    pub fn slice(&self, items: Range<usize>) -> &[usize] {
        &self.counts[items]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_larger_count_moves_the_items_after_it() {
        let mut index = Counts::new(vec![1; 5]);
        index.set(1, 3);
        assert_eq!(index.total(), 7);
        assert_eq!(index.start_of(2), 4);
        assert_eq!(index.item_at(0), (0, 0));
        assert_eq!(index.item_at(1), (1, 1));
        assert_eq!(index.item_at(3), (1, 1));
        assert_eq!(index.item_at(4), (2, 4));
        assert_eq!(index.item_at(99), (4, 6));
    }

    #[test]
    fn splicing_replaces_items_and_their_sums() {
        let mut index = Counts::new(vec![1, 3, 2, 1]);
        // Items 1 and 2 become 4 items.
        index.splice(1..3, vec![3, 1, 1, 1]);
        assert_eq!(index.len(), 6);
        assert_eq!(index.slice(0..6), [1, 3, 1, 1, 1, 1]);
        assert_eq!(index.total(), 8);
        // Joining them again.
        index.splice(1..5, vec![3]);
        assert_eq!(index.len(), 3);
        assert_eq!(index.total(), 5);
        // Same length: updated in place.
        index.splice(0..2, vec![2, 2]);
        assert_eq!(index.start_of(2), 4);
    }
}
