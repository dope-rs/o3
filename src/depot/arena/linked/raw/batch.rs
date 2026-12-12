use std::num::NonZero;

use crate::depot::{
    arena::{self, linked},
    array::copy,
};

/// Initialized slots retained by their exact owner until publication or refund.
#[must_use]
pub struct Batch<'a, N: arena::raw::LinkedNode, const C: usize> {
    pub(super) owner: &'a mut linked::raw::Fixed<N>,
    pub(super) indices: copy::IntoIter<NonZero<u16>, C>,
}

impl<N: arena::raw::LinkedNode, const C: usize> Batch<'_, N, C> {
    /// Publishes the next reserved physical slot and lends its initialized node.
    pub fn take(&mut self) -> Option<(NonZero<u16>, &mut N)> {
        let index = self.indices.next()?;
        // SAFETY: reserve initialized exactly len indices and retains all their
        // distinct live slots under this exclusive owner until publication.
        let node = unsafe {
            self.owner
                .parts()
                .1
                .get_unchecked_mut(usize::from(index.get() - 1))
        };
        Some((index, node))
    }

    pub fn get_mut(&mut self, index: NonZero<u16>) -> Option<&mut N> {
        self.owner.get_mut(index)
    }
}

impl<N: arena::raw::LinkedNode, const C: usize> Drop for Batch<'_, N, C> {
    fn drop(&mut self) {
        let pending = self.indices.len();
        if pending == 0 {
            return;
        }
        let (state, nodes) = self.owner.parts();
        for index in &mut self.indices {
            // SAFETY: all remaining indices were initialized at reservation. Neither
            // publication nor safe node access can free an unpublished reservation.
            unsafe { state.recycle(index, nodes.get_unchecked_mut(usize::from(index.get() - 1))) };
        }
        state.available = state.available.wrapping_add(pending as u16);
    }
}
