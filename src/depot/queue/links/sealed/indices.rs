use std::{cell, mem, num::NonZero, ops::Range};

use crate::{
    base::num::{self, bounded, sealed},
    depot::{
        capacity,
        queue::{At, links},
    },
};
/// One live compact topology index, excluding the `Index::END` sentinel.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Index(NonZero<u32>);

impl Index {
    pub(in crate::depot) const END: u32 = u32::MAX;
    pub(in crate::depot) const ZERO: Self = Self(NonZero::<u32>::MAX);

    pub fn try_new(index: usize) -> Option<Self> {
        Self::within(index, Self::END)
    }

    pub(in crate::depot::queue) fn ordinal(index: usize) -> Self {
        Self::from(NonZero::<u32>::MIN.saturating_add(index as u32))
    }

    pub(in crate::depot::queue) fn within(index: usize, count: u32) -> Option<Self> {
        if index >= count as usize {
            return None;
        }
        // SAFETY: the upper bound is a u32, so every accepted index excludes END.
        Some(unsafe { Self::new_usize(index) })
    }

    pub(in crate::depot::queue) fn resolve<T>(place: At<'_, [T], capacity::Physical>) -> &T {
        let (owner, index) = place.parts();
        unsafe { owner.get_unchecked(index.get()) }
    }

    pub fn positions(range: Range<u32>) -> impl Iterator<Item = Self> {
        // SAFETY: the exclusive upper bound excludes the sentinel.
        range.map(|position| unsafe { Self::new_raw(position) })
    }

    pub(crate) const fn decode(raw: u32) -> Option<Self> {
        match NonZero::new(!raw) {
            Some(index) => Some(Self(index)),
            None => None,
        }
    }

    pub(crate) const fn encode(index: Option<Self>) -> u32 {
        match index {
            Some(index) => index.raw(),
            None => Self::END,
        }
    }

    /// # Safety
    /// `index` is below the compact `Index::END` sentinel.
    pub(in crate::depot) const unsafe fn new_usize(index: usize) -> Self {
        unsafe { Self::new_raw(index as u32) }
    }

    /// # Safety
    /// `raw` is not the compact `Index::END` sentinel.
    pub(crate) const unsafe fn new_raw(raw: u32) -> Self {
        Self(unsafe { NonZero::new_unchecked(!raw) })
    }

    pub const fn get(self) -> usize {
        self.raw() as usize
    }

    pub const fn raw(self) -> u32 {
        !self.0.get()
    }

    pub(in crate::depot) const fn endpoint(self) -> NonZero<u32> {
        self.0
    }

    pub(in crate::depot::queue) const fn from_tag(endpoint: NonZero<u32>) -> Self {
        Self(endpoint)
    }

    pub const fn position(self) -> NonZero<u32> {
        self.0.cast_signed().wrapping_neg().cast_unsigned()
    }

    pub fn is_linked(self, hook: &links::Hook) -> bool {
        hook.previous.get() != self.raw()
    }
}

impl sealed::Sealed for Index {}

impl num::raw::Word for Index {
    const ZERO: Self = Index::ZERO;
    const MAX: NonZero<usize> = NonZero::<usize>::MIN.saturating_add(u32::MAX as usize - 2);

    fn offset(self) -> usize {
        self.raw() as usize
    }

    unsafe fn from_offset(offset: usize) -> Self {
        unsafe { Self::new_usize(offset) }
    }
}

impl<const MAX: u32> From<bounded::raw::U32<0, MAX>> for Index {
    fn from(index: bounded::raw::U32<0, MAX>) -> Self {
        const { assert!(MAX < u32::MAX) };
        // SAFETY: the bounded index excludes Index::END, so its complement is nonzero.
        unsafe { Self::new_raw(index.get()) }
    }
}

/// Converts a one-based position into its non-sentinel slot index.
impl From<NonZero<u32>> for Index {
    fn from(position: NonZero<u32>) -> Self {
        Self(position.cast_signed().wrapping_neg().cast_unsigned())
    }
}

const _: () = {
    assert!(std::mem::size_of::<Index>() == std::mem::size_of::<u32>());
    assert!(std::mem::size_of::<Option<Index>>() == std::mem::size_of::<u32>());
};

#[repr(transparent)]
pub struct Free(cell::Cell<Option<Index>>);

impl Free {
    pub fn seeded(cap: usize) -> Self {
        Self(cell::Cell::new((cap != 0).then_some(Index::ZERO)))
    }

    pub fn front(&self) -> Option<Index> {
        self.0.get()
    }

    /// # Safety
    /// This hook is the free head. The caller overwrites its links before they are observed.
    pub(in crate::depot) unsafe fn acquire_hook(&self, hook: &links::Hook) {
        self.0.set(hook.next_index());
    }

    pub fn recycle(&self, vacant: links::raw::Detached<'_>) {
        let (hook, index) = vacant.into_parts();
        hook.previous.set(index.raw());
        hook.next.set(Index::encode(self.0.get()));
        self.0.set(Some(index));
    }
}

const _: () = assert!(mem::size_of::<Free>() == mem::size_of::<u32>());
