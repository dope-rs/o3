use crate::{
    alloc,
    depot::{capacity::Count, index::set, queue::pool},
};

pub struct Paired<'a, T, U, Tag, const N: usize> {
    pub(in crate::depot::queue) state: &'a set::State<Tag, usize, N>,
    pub(in crate::depot::queue) first: pool::Lanes<T>,
    pub(in crate::depot::queue) second: pool::Lanes<U>,
}

impl<'a, T, U, Tag, const N: usize> Paired<'a, T, U, Tag, N> {
    pub(in crate::depot::queue) fn try_new(
        state: &'a set::State<Tag, usize, N>,
        first: Count,
        second: Count,
    ) -> Result<Self, alloc::Error> {
        let extent = Count::new(state.capacity() as u32);
        Ok(Self {
            state,
            first: pool::Lanes::try_new(pool::Plan::from_counts(first, extent))?,
            second: pool::Lanes::try_new(pool::Plan::from_counts(second, extent))?,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.first.available() == self.first.capacity()
            && self.second.available() == self.second.capacity()
    }
}
