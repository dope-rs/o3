use std::{mem::ManuallyDrop, num::NonZero, ptr};

use crate::buffer::segments::key::Key;
use crate::{
    alloc,
    buffer::{self, resident, segments, storage},
    mem::{self, Rejected},
};
use chain::{head, pop_front};

mod chain;
mod hold;
mod normalize;
mod pool;
mod ranges;
mod view;

pub mod raw {
    use super::{Data, State};
    use crate::{
        buffer::{resident, storage},
        mem,
    };

    /// # Safety
    /// key is nonempty, sole in root, with no outstanding node or byte loans.
    pub unsafe fn from_plain<'d>(
        root: mem::raw::Owner<Header<storage::NonEmpty<resident::Shared<'d>>>>,
        key: Key,
    ) -> Data<'d, std::convert::Infallible, std::convert::Infallible> {
        Data {
            state: State::Plain { root, key },
        }
    }
    pub use super::normalize::{Progress, try_step as normalize};
    pub use super::{
        chain::{clear_key, front, pop_front, pop_prefix, try_page},
        hold::raw::release,
        pool::Header,
    };
    pub use crate::buffer::segments::key::Key;
}

pub use normalize::Normalize;
pub use ranges::{Header, Iter, Owned};
pub use view::{Cursor, Segments, View};

#[derive(Debug)]
pub struct Data<'d, Inline: Copy = (), Ranges: Copy = ()> {
    state: State<'d, Inline, Ranges>,
}

#[derive(Debug)]
enum State<'d, Inline: Copy, Ranges: Copy> {
    Contiguous {
        owner: storage::NonEmpty<resident::Shared<'d>>,
        inline: Inline,
    },
    Ranges {
        owner: ranges::Owned<'d>,
        ranges: Ranges,
    },
    Plain {
        root: mem::raw::Owner<pool::Header<storage::NonEmpty<resident::Shared<'d>>>>,
        key: Key,
    },
    Ranged {
        root: mem::raw::Owner<pool::Header<Part<'d>, NonZero<u32>>>,
        key: Key,
        ranges: Ranges,
    },
}

impl<I: Copy, R: Copy> Drop for Data<'_, I, R> {
    fn drop(&mut self) {
        match &self.state {
            State::Contiguous { .. } | State::Ranges { .. } => {}
            State::Plain { root, key } => unsafe { chain::clear_key(root.get(), key) },
            State::Ranged { root, key, .. } => unsafe { chain::clear_key(root.get(), key) },
        }
    }
}

#[derive(Debug)]
pub enum Part<'d, R: Copy = ()> {
    Contiguous(storage::NonEmpty<resident::Shared<'d>>),
    Ranges(ranges::Owned<'d>, R),
}

impl<'d> From<storage::NonEmpty<resident::Shared<'d>>> for Part<'d> {
    fn from(owner: storage::NonEmpty<resident::Shared<'d>>) -> Self {
        Self::Contiguous(owner)
    }
}

impl<'d, R: Copy> Part<'d, R> {
    fn count(&self) -> NonZero<u32> {
        match self {
            Self::Contiguous(_) => NonZero::<u32>::MIN,
            Self::Ranges(owner, _) => owner.count(),
        }
    }

    fn len(&self) -> NonZero<usize> {
        match self {
            Self::Contiguous(owner) => owner.len(),
            Self::Ranges(owner, _) => owner.len,
        }
    }

    fn resident(&self) -> usize {
        match self {
            Self::Contiguous(owner) => buffer::Residency::resident(owner),
            Self::Ranges(owner, _) => owner.resident(),
        }
    }

    fn first(&self) -> &[u8] {
        match self {
            Self::Contiguous(owner) => owner.as_ref(),
            Self::Ranges(owner, _) => owner.first(),
        }
    }
}

impl<'d, R: Copy> From<Part<'d, R>> for Data<'d, (), R> {
    fn from(part: Part<'d, R>) -> Self {
        Self {
            state: match part {
                Part::Contiguous(owner) => State::Contiguous { owner, inline: () },
                Part::Ranges(owner, ranges) => State::Ranges { owner, ranges },
            },
        }
    }
}

impl<'d, R: Copy> Data<'d, (), R> {
    pub fn new(owner: resident::Shared<'d>) -> Option<Self> {
        storage::NonEmpty::try_new(owner).ok().map(Self::from)
    }
}

impl<'d, R: Copy> From<storage::NonEmpty<resident::Shared<'d>>> for Data<'d, (), R> {
    fn from(owner: storage::NonEmpty<resident::Shared<'d>>) -> Self {
        Self {
            state: State::Contiguous { owner, inline: () },
        }
    }
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    pub fn into_inline(self) -> Data<'d, (), R> {
        let source = ManuallyDrop::new(self);
        Data {
            state: match unsafe { ptr::read(&source.state) } {
                State::Contiguous { owner, .. } => State::Contiguous { owner, inline: () },
                State::Ranges { owner, ranges } => State::Ranges { owner, ranges },
                State::Plain { root, key } => State::Plain { root, key },
                State::Ranged { root, key, ranges } => State::Ranged { root, key, ranges },
            },
        }
    }
}

impl<'d> Data<'d> {
    /// # Safety
    /// The ranges are nonempty, in bounds, and have the admitted count and sum.
    pub(in crate::buffer) unsafe fn from_ranges<N: buffer::raw::Length>(
        mut source: resident::Shared<'d>,
        ranges: &[(N, N)],
        count: segments::Count,
        len: usize,
    ) -> Result<Option<Self>, Rejected<resident::Shared<'d>, alloc::Error>> {
        Ok(Some(match count.kind() {
            segments::Kind::Empty => return Ok(None),
            segments::Kind::One => {
                let &(start, end) = unsafe { &*ranges.as_ptr() };
                unsafe { source.restrict(start.into_usize()..end.into_usize()) };
                Self::from(unsafe { storage::NonEmpty::assume(source) })
            }
            segments::Kind::Many(count) => {
                let owner =
                    unsafe { ranges::Owned::try_new(source, ranges, count.nonzero(), len) }?;
                Self {
                    state: State::Ranges { owner, ranges: () },
                }
            }
        }))
    }

    pub(in crate::buffer) fn allocate_ranges(
        count: NonZero<u32>,
    ) -> Result<ranges::Allocation<'d>, alloc::Error> {
        ranges::Owned::allocate(count)
    }

    /// # Safety
    /// Every range is nonempty and in bounds; count and len are their exact sums.
    pub(in crate::buffer) unsafe fn from_allocated_ranges<N: buffer::raw::Length>(
        allocation: ranges::Allocation<'d>,
        source: resident::Shared<'d>,
        ranges: &[(N, N)],
        count: NonZero<u32>,
        len: usize,
    ) -> Self {
        Self {
            state: State::Ranges {
                owner: unsafe { ranges::Owned::initialize(allocation, source, ranges, count, len) },
                ranges: (),
            },
        }
    }
}

impl<'d> From<Data<'d, (), std::convert::Infallible>> for Data<'d> {
    fn from(source: Data<'d, (), std::convert::Infallible>) -> Self {
        let source = ManuallyDrop::new(source);
        Self {
            state: match unsafe { ptr::read(&source.state) } {
                State::Contiguous { owner, inline: () } => State::Contiguous { owner, inline: () },
                State::Plain { root, key } => State::Plain { root, key },
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match ranges {},
            },
        }
    }
}
