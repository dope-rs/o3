use crate::buffer::storage::provided::Sealed;
use std::{cell, fmt::Debug, mem::MaybeUninit, num::NonZero};

/// Static storage layout for a provided registration.
pub trait Layout: Sealed + Debug + Unpin {
    type Slot;
    type Shared;
    type Ordinal: Copy + crate::alloc::Blank;
    /// # Safety
    /// This slot holds its admitted live projection.
    unsafe fn resident(slot: &cell::Cell<MaybeUninit<Self::Slot>>, shared: &Self::Shared) -> u32;
}

impl Layout for () {
    type Slot = ();
    type Shared = NonZero<u32>;
    type Ordinal = u16;
    unsafe fn resident(_: &cell::Cell<MaybeUninit<()>>, shared: &Self::Shared) -> u32 {
        shared.get()
    }
}

impl Layout for cell::Cell<u32> {
    type Slot = u32;
    type Shared = ();
    type Ordinal = ();
    unsafe fn resident(slot: &cell::Cell<MaybeUninit<u32>>, _: &()) -> u32 {
        // SAFETY: publication initialized this exact slot's admitted capacity.
        unsafe { slot.get().assume_init() }
    }
}
