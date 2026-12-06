use crate::depot::queue::indexed::fifo::store::{Entry, Store};
use crate::depot::queue::links;

pub struct Lane<'a, T, P, const N: usize, C: crate::depot::raw::ChainCount, const Q: usize>(
    pub(in crate::depot::queue::indexed::fifo::store) &'a Store<T, P, N, C>,
);

impl<'a, T, P, const N: usize, C: crate::depot::raw::ChainCount, const Q: usize>
    Lane<'a, T, P, N, C, Q>
{
    pub(in crate::depot::queue) fn chain(&self) -> &'a links::raw::Chain<C> {
        &self.0.block.state()[Q]
    }

    pub(in crate::depot::queue) fn head(&self) -> Option<Entry<'a, T, P, N, C>> {
        let index = self.chain().first()?;
        // SAFETY: the live head is in this lane’s original block.
        Some(unsafe { self.0.at(index) })
    }

    pub fn is_empty(&self) -> bool {
        self.chain().is_empty()
    }
}

impl<'a, T: Copy, P, const N: usize, C: crate::depot::raw::ChainCount, const Q: usize>
    Lane<'a, T, P, N, C, Q>
{
    pub fn front(&self) -> Option<T> {
        let head = self.head()?;
        // SAFETY: the selected plane retains its initialized Copy payload.
        Some(unsafe { (*head.value::<Q>()).assume_init_read() })
    }
}

impl<'a, P, const N: usize, const Q: usize> Lane<'a, (), P, N, u32, Q> {
    pub fn first(&self) -> Option<&'a P> {
        Some(self.head()?.state())
    }

    pub fn len(&self) -> usize {
        self.chain().len()
    }
}

impl<'a, T: Copy, P, const N: usize, const Q: usize> Lane<'a, T, P, N, (), Q> {
    /// Removes one copied payload while retaining its physical slot and other planes.
    pub fn next(&self) -> Option<(Entry<'a, T, P, N, ()>, T)> {
        let head = self.head()?;
        // SAFETY: the selected chain retains this head through removal.
        let value = unsafe { head.take::<Q, true>() };
        Some((head, value))
    }

    pub fn pop_front(&self) -> Option<(usize, &'a P, T)> {
        let (head, value) = self.next()?;
        Some((head.index(), head.state(), value))
    }
}
