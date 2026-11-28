//! A Fenwick tree: prefix sums with O(log n) updates and searches.

use std::ops::{Add, Sub};

/// Prefix sums over `T`. `nodes[i]` covers the items `i - lowbit(i)..i`;
/// `nodes[0]` is unused.
#[derive(Debug, Clone)]
pub struct Fenwick<T> {
    nodes: Vec<T>,
}

impl<T> Fenwick<T>
where
    T: Copy + Default + Add<Output = T> + Sub<Output = T>,
{
    pub fn build(items: impl IntoIterator<Item = T>) -> Self {
        let mut nodes = vec![T::default()];
        nodes.extend(items);
        for index in 1..nodes.len() {
            let parent = index + lowbit(index);
            if parent < nodes.len() {
                nodes[parent] = nodes[parent] + nodes[index];
            }
        }
        Self { nodes }
    }

    pub fn len(&self) -> usize {
        self.nodes.len() - 1
    }

    /// The sum of the first `count` items.
    pub fn prefix(&self, count: usize) -> T {
        let mut sum = T::default();
        let mut index = count;
        while index > 0 {
            sum = sum + self.nodes[index];
            index -= lowbit(index);
        }
        sum
    }

    pub fn total(&self) -> T {
        self.prefix(self.len())
    }

    pub fn get(&self, index: usize) -> T {
        self.prefix(index + 1) - self.prefix(index)
    }

    /// Change item `index` from `old` to `new`.
    pub fn update(&mut self, index: usize, old: T, new: T) {
        let mut node = index + 1;
        while node < self.nodes.len() {
            self.nodes[node] = self.nodes[node] + new - old;
            node += lowbit(node);
        }
    }

    /// The most leading items whose sum satisfies `fits`, and that sum.
    /// `fits` must hold for the sums of a run of leading counts, then fail.
    pub fn search(&self, fits: impl Fn(T) -> bool) -> (usize, T) {
        let len = self.len();
        let (mut count, mut sum) = (0, T::default());
        let mut step = if len == 0 { 0 } else { 1 << len.ilog2() };
        while step > 0 {
            let next = count + step;
            if next <= len {
                let candidate = sum + self.nodes[next];
                if fits(candidate) {
                    count = next;
                    sum = candidate;
                }
            }
            step >>= 1;
        }
        (count, sum)
    }
}

fn lowbit(index: usize) -> usize {
    index & index.wrapping_neg()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_updates_and_searches_match_a_plain_sum() {
        let mut items: Vec<usize> = (0..37).map(|index| index % 5 + 1).collect();
        let mut tree = Fenwick::build(items.iter().copied());
        tree.update(10, items[10], 9);
        items[10] = 9;
        for count in 0..=items.len() {
            let sum: usize = items[..count].iter().sum();
            assert_eq!(tree.prefix(count), sum);
            assert_eq!(tree.search(|prefix| prefix <= sum), (count, sum));
        }
        assert_eq!(tree.get(10), 9);
        assert_eq!(Fenwick::<usize>::build([]).search(|_| true), (0, 0));
    }
}
