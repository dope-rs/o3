//! Generation-aware resident values indexed by the fixed hash directory.
//! Values stay stable while compact positions form the directory.

use std::mem;

pub use plan::Plan;

use crate::{
    alloc,
    base::num::bounded,
    depot::{arena::slab::key, map, queue::links},
};
use runtime::entry;
pub mod errors;
pub mod runtime;

pub(in crate::depot) use core::Core;
pub use vacant::Vacant;

mod core;
mod plan;
mod vacant;

type Fields<T> = alloc::raw::Tail<
    alloc::raw::Tail<
        alloc::raw::Tail<
            <map::raw::Layout<bounded::raw::U32<0, { u32::MAX - 1 }>> as alloc::raw::Recipe>::Fields,
            Meta,
        >,
        bounded::raw::U32<0, { u32::MAX - 1 }>,
    >,
    mem::MaybeUninit<T>,
>;

const VACANT: u32 = 1 << 31;

#[derive(Clone, Copy, PartialEq)]
#[repr(transparent)]
pub(in crate::depot) struct Bucket(u32);

impl Bucket {
    pub(in crate::depot) const NONE: Self = Self(u32::MAX);

    /// # Safety
    /// `index` must belong to a resident-hash directory whose validated shape
    /// bounds every bucket index below `u32::MAX`.
    pub(in crate::depot) const unsafe fn new(index: usize) -> Self {
        Self(index as u32)
    }

    pub(in crate::depot) fn occupied<T, Tag>(
        indexed: &entry::Live<'_, T, Tag, entry::Occupied>,
    ) -> map::raw::Occupied {
        let bucket = unsafe { indexed.core.meta(indexed.index) }.bucket;
        unsafe { map::raw::Occupied::new(bucket.0 as usize) }
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(in crate::depot) struct Meta {
    pub(in crate::depot) generation: key::Generation,
    pub(in crate::depot) slot: u32,
    pub(in crate::depot) bucket: Bucket,
}

impl Meta {
    const FREE: u32 = (1 << 31) - 1;

    pub(in crate::depot) fn vacant(next: Option<links::Index>) -> Self {
        Self {
            generation: key::Generation::MIN,
            slot: VACANT | next.map_or(Self::FREE, links::Index::raw),
            bucket: Bucket::NONE,
        }
    }

    pub(in crate::depot) const fn is_live(&self) -> bool {
        self.slot & VACANT == 0
    }

    pub(in crate::depot) fn next(&self) -> Option<links::Index> {
        let next = self.slot & Self::FREE;
        if next == Self::FREE {
            None
        } else {
            // SAFETY: the packed free link retains its original allocation index.
            Some(unsafe { links::Index::new_raw(next) })
        }
    }
}

const _: () = assert!(mem::size_of::<Meta>() == 3 * mem::size_of::<u32>());
const _: () = assert!(mem::size_of::<Bucket>() == mem::size_of::<u32>());
