use std::num::NonZero;

pub(in crate::buffer::segments::chain) use join::{Joined, Promotion, Rejected};
pub(in crate::buffer::segments) use remove::Multi;
use segments::{assembly, assembly::total};

use crate::{
    buffer,
    buffer::{
        segments,
        segments::{Key, handles},
        storage::NonEmpty,
    },
    depot::{arena::linked::slots, capacity},
};

pub(in crate::buffer::segments) mod drain;

mod insert;
mod join;
mod remove;

pub(in crate::buffer::segments) enum Cause {
    Nodes(capacity::Shortage),
    Descriptors(capacity::Shortage),
}

impl Cause {
    pub(in crate::buffer::segments) fn into_error(self) -> segments::Error {
        match self {
            Self::Nodes(cause) => segments::Error::SegmentCapacity(cause),
            Self::Descriptors(cause) => segments::Error::ChainCapacity(cause),
        }
    }

    pub(in crate::buffer::segments) fn allocation(
        self,
        error: crate::alloc::Error,
    ) -> assembly::Error {
        match self {
            Self::Nodes(shortage) => assembly::Error::Nodes {
                shortage,
                allocation: error,
            },
            Self::Descriptors(shortage) => assembly::Error::Descriptors {
                shortage,
                allocation: error,
            },
        }
    }
}

impl<T: buffer::raw::Segment> segments::Exact<T, ()> {
    pub(in crate::buffer::segments::chain) fn try_pair(
        first: &NonEmpty<T>,
        second: &NonEmpty<T>,
    ) -> Result<Self, assembly::Error> {
        let sum = segments::Totals::try_new(
            segments::Count::ONE,
            first.len().get(),
            buffer::Residency::resident(first),
            second,
        )
        .map_err(assembly::Error::Total)?;
        Self::try_reserve(segments::Count::TWO, sum).map_err(assembly::Error::Metadata)
    }
}

impl segments::Totals {
    pub(in crate::buffer::segments::chain) fn try_new<T: buffer::raw::Segment>(
        current: segments::Count,
        len: usize,
        resident: usize,
        item: &NonEmpty<T>,
    ) -> Result<Self, total::Error> {
        let added = segments::Count::ONE;
        let count = total::Error::count(current, added)?;
        let added = item.len().get();
        let len = total::Error::logical(len, added)?;
        let added = buffer::Residency::resident(item);
        let resident = total::Error::resident(resident, added)?;
        Ok(Self {
            // SAFETY: checked addition of one excludes zero.
            count: unsafe { NonZero::new_unchecked(count.into_raw()) },
            len,
            resident,
        })
    }
}

pub(in crate::buffer::segments) trait Part<T> {
    /// # Safety
    /// The private target has an uninitialized run for this part at `start`.
    /// Unless LAST, the next part starts at the returned index.
    unsafe fn move_to<const LAST: bool>(self, nodes: &slots::Store<NonEmpty<T>>, start: u32)
    -> u32;
}

impl<T> Part<T> for NonEmpty<T> {
    unsafe fn move_to<const LAST: bool>(
        self,
        nodes: &slots::Store<NonEmpty<T>>,
        start: u32,
    ) -> u32 {
        let next = start + 1;
        let after = if LAST {
            slots::Index::<()>::NONE.raw()
        } else {
            next
        };
        unsafe { slots::Node::write(nodes.pointer().as_ptr().add(start as usize), self, after) };
        next
    }
}

impl<T: buffer::raw::Segment> Part<T> for &mut Multi<'_, T, segments::Pool<T>> {
    unsafe fn move_to<const LAST: bool>(
        self,
        nodes: &slots::Store<NonEmpty<T>>,
        start: u32,
    ) -> u32 {
        let source = &mut *self.sequence;
        // SAFETY: the exclusive edit holds the source's live descriptor and whole partition.
        let desc = unsafe { handles::descriptors(&source.handle).take::<_, true>(self.index) };
        source.key = Key::EMPTY;
        let count = desc.totals.count.get();
        let next = start + count;
        let after = if LAST {
            slots::Index::<()>::NONE.raw()
        } else {
            next
        };
        // SAFETY: the complete source partition fits at the target's private frontier.
        unsafe {
            nodes.move_run::<true, _>(
                handles::nodes(&source.handle),
                (desc.links.head_raw(), desc.links.tail_raw()),
                after,
                count,
                start,
            )
        };
        next
    }
}
