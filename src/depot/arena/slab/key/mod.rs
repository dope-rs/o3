use crate::base::num::{self, bounded, sealed::Sealed};
use crate::mem::Rejected;
use std::{convert, marker, mem, num::NonZero};

use crate::depot::{
    self,
    arena::slab::{self, entries},
    capacity,
    queue::links,
};

pub mod cycle;
mod sealed;
pub use sealed::parts::Parts;

/// The physical observation paired with the original branded key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation<const MAX: u32 = { u32::MAX }, B = (), R = (), C = capacity::Count> {
    Index { capacity: C },
    Free { actual: Generation<MAX> },
    Reserved { actual: Generation<MAX> },
    Retired { actual: Generation<MAX>, retired: R },
    Generation { actual: Generation<MAX> },
    Busy { actual: Generation<MAX>, borrow: B },
}

const _: () = assert!(mem::size_of::<Observation>() == 2 * mem::size_of::<u32>());

#[derive(Debug)]
#[repr(transparent)]
pub struct Handle<Tag = (), const MAX: u32 = { u32::MAX }, I = u32> {
    parts: Parts<MAX, I>,
    marker: marker::PhantomData<*mut Tag>,
}

impl<Tag, const MAX: u32, const END: u32> Handle<Tag, MAX, bounded::raw::U32<0, END>> {
    pub const fn from_index(index: bounded::raw::U32<0, END>, epoch: Generation<MAX>) -> Self {
        Self::new(index, epoch)
    }
}

impl<Tag, const MAX: u32> Handle<Tag, MAX> {
    #[doc(hidden)]
    pub const fn from_parts(parts: Parts<MAX>) -> Self {
        Self::new(parts.index, parts.epoch)
    }

    pub const fn parts(self) -> Parts<MAX> {
        self.parts
    }

    pub fn exact<T, const N: usize, M: entries::Mode>(
        self,
        owner: &slab::Store<T, Tag, MAX, N, M>,
    ) -> Option<links::Index> {
        Some(slab::raw::Position::key(&owner.core, self.parts)?.index())
    }

    pub fn lodged<T, const N: usize, const RECYCLE: bool, L: Copy + Eq>(
        self,
        owner: &slab::Store<T, Tag, MAX, N, entries::Exclusive<RECYCLE, L>>,
    ) -> Option<(links::Index, Option<L>)>
    where
        cycle::Mode<RECYCLE>: cycle::Policy,
    {
        let (live, mark) = slab::raw::Parked::<T, Tag, MAX, _, N>::keyed(&owner.core, self.parts)?;
        Some((live.index(), mark))
    }
}

impl<Tag, const MAX: u32, I: depot::raw::Compact> From<Handle<Tag, MAX, I>> for Parts<MAX> {
    fn from(key: Handle<Tag, MAX, I>) -> Self {
        Self::new(key.index().into_raw(), key.generation())
    }
}

impl<Tag, const MAX: u32, I> Handle<Tag, MAX, I> {
    pub(in crate::depot) const fn new(index: I, epoch: Generation<MAX>) -> Self {
        Self {
            parts: Parts { index, epoch },
            marker: marker::PhantomData,
        }
    }
}

impl<Tag, const MAX: u32, I: Copy> Handle<Tag, MAX, I> {
    pub const fn index(self) -> I {
        self.parts.index
    }

    pub const fn generation(self) -> Generation<MAX> {
        self.parts.epoch
    }
}

impl<Tag, const MAX: u32, I: Copy> Clone for Handle<Tag, MAX, I> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Tag, const MAX: u32, I: Copy> Copy for Handle<Tag, MAX, I> {}

impl<Tag, const MAX: u32, I: depot::raw::Compact> PartialEq for Handle<Tag, MAX, I> {
    fn eq(&self, other: &Self) -> bool {
        Parts::from(*self).into_raw() == Parts::from(*other).into_raw()
    }
}

impl<Tag, const MAX: u32, I: depot::raw::Compact> Eq for Handle<Tag, MAX, I> {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Generation<const MAX: u32 = { u32::MAX }>(NonZero<u32>);

impl<const MAX: u32> Generation<MAX> {
    pub const MIN: Self = {
        assert!(MAX != 0, "generation limit must be nonzero");
        Self(NonZero::<u32>::MIN)
    };

    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The retained generation as its nonzero wire value, without a second check.
    pub const fn nonzero(self) -> NonZero<u32> {
        self.0
    }

    #[must_use]
    pub const fn checked_add(self, value: u32) -> Option<Self> {
        match self.0.checked_add(value) {
            Some(next) if next.get() <= MAX => Some(Self(next)),
            _ => None,
        }
    }
}

impl<const MAX: u32> Default for Generation<MAX> {
    fn default() -> Self {
        const { Self::MIN }
    }
}

impl<const MAX: u32> num::Step for Generation<MAX> {
    const INITIAL: Self = Self::MIN;

    fn next(self) -> Option<Self> {
        self.checked_add(1)
    }
}

const _: () = {
    assert!(mem::size_of::<Generation>() == mem::size_of::<u32>());
    assert!(mem::size_of::<Option<Generation>>() == mem::size_of::<Generation>());
    assert!(mem::size_of::<Parts>() == mem::size_of::<u64>());
    assert!(mem::size_of::<Option<Parts>>() == mem::size_of::<Parts>());
    assert!(mem::size_of::<Handle>() == mem::size_of::<Parts>());
    assert!(mem::size_of::<Option<Handle>>() == mem::size_of::<Handle>());
};

impl<const MAX: u32, B, R, C: Copy> Observation<MAX, B, R, C> {
    pub fn as_ref(&self) -> Observation<MAX, &B, &R, C> {
        match self {
            Self::Index { capacity } => Observation::Index {
                capacity: *capacity,
            },
            Self::Free { actual } => Observation::Free { actual: *actual },
            Self::Reserved { actual } => Observation::Reserved { actual: *actual },
            Self::Retired { actual, retired } => Observation::Retired {
                actual: *actual,
                retired,
            },
            Self::Generation { actual } => Observation::Generation { actual: *actual },
            Self::Busy { actual, borrow } => Observation::Busy {
                actual: *actual,
                borrow,
            },
        }
    }
}
const _: () = {
    assert!(size_of::<Rejected<Handle, Observation>>() == 2 * size_of::<u64>());
    assert!(
        size_of::<Option<Rejected<Handle, Observation>>>()
            == size_of::<Rejected<Handle, Observation>>()
    );
    assert!(
        size_of::<(
            Handle,
            Observation<{ u32::MAX }, convert::Infallible, (), convert::Infallible>
        )>() == 2 * size_of::<u64>()
    );
};

impl<const MAX: u32> Sealed for Generation<MAX> {}

const _: () = assert!(
    size_of::<
        Option<(
            Handle,
            Observation<{ u32::MAX }, convert::Infallible, (), convert::Infallible>
        )>,
    >() == size_of::<(
        Handle,
        Observation<{ u32::MAX }, convert::Infallible, (), convert::Infallible>
    )>()
);
