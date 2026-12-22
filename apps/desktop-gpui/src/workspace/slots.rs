//! Sparse storage keyed by the offset in Core's ordered snapshot. The first
//! page is one block, subsequent pages are four. Jumping to a distant photo
//! allocates only empty vector headers for the intervening blocks.
use std::ops::{Index, IndexMut};

pub(crate) const FIRST_PAGE: usize = 128;
pub(crate) const NEXT_PAGE: usize = FIRST_PAGE * 4;

pub struct Slots<T>(Vec<Vec<T>>);

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Slots<T> {
    pub(super) fn push_at(&mut self, index: usize, item: T) {
        let block = index / FIRST_PAGE;
        if block >= self.0.len() {
            self.0.resize_with(block + 1, Vec::new);
        }
        let items = &mut self.0[block];
        debug_assert_eq!(items.len(), index % FIRST_PAGE);
        items.push(item);
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.0
            .get(index / FIRST_PAGE)
            .is_some_and(|block| index % FIRST_PAGE < block.len())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.0.iter_mut().flatten()
    }

    pub(super) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, block)| {
            let start = i * FIRST_PAGE;
            start..start + block.len()
        })
    }
}

impl<T> Index<usize> for Slots<T> {
    type Output = T;

    fn index(&self, index: usize) -> &T {
        &self.0[index / FIRST_PAGE][index % FIRST_PAGE]
    }
}

impl<T> IndexMut<usize> for Slots<T> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        &mut self.0[index / FIRST_PAGE][index % FIRST_PAGE]
    }
}
