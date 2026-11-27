use std::{iter::FusedIterator, num::NonZero};

use hold::ranges;

use crate::{
    buffer,
    buffer::{hold, segments},
};

/// Views over one completely validated compact range sequence.
pub struct Iter<'plan, 'ranges, S, N = u32> {
    plan: &'plan ranges::Set<'ranges, S, N>,
    remaining: segments::Count,
}

impl<'plan, 'ranges, S: buffer::raw::Source, N: buffer::raw::Length> Iter<'plan, 'ranges, S, N>
{
    pub(super) const fn new(plan: &'plan ranges::Set<'ranges, S, N>) -> Self {
        Self {
            plan,
            remaining: plan.count(),
        }
    }
}

impl<'plan, S: buffer::raw::Source, N: buffer::raw::Length> Iterator
    for Iter<'plan, '_, S, N>
{
    type Item = buffer::View<'plan, S>;

    fn next(&mut self) -> Option<Self::Item> {
        let left = NonZero::new(self.remaining.into_raw())?.get();
        let plan = self.plan;
        let total = plan.count().into_raw();
        let index = (total - left) as usize;
        // SAFETY: `Iter::new` binds this private cursor to `plan` and its exact
        // validated count. Every yielded item decrements it once, so nonzero
        // `left` proves both the range index and the successor count.
        let (start, end) = unsafe { *plan.ranges.as_ptr().add(index) };
        self.remaining = segments::Count::new(left - 1);
        Some(plan.view(start, end))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.remaining.into_raw() as usize;
        (left, Some(left))
    }
}

impl<S: buffer::raw::Source, N: buffer::raw::Length> ExactSizeIterator for Iter<'_, '_, S, N> {}
impl<S: buffer::raw::Source, N: buffer::raw::Length> FusedIterator for Iter<'_, '_, S, N> {}

const _: () = assert!(size_of::<Iter<'static, 'static, &'static [u8]>>() == 2 * size_of::<usize>());
