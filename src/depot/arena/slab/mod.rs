use crate::alloc;
use crate::depot::{
    arena::slab::{self, key::cycle},
    capacity,
    queue::links,
};
use crate::mem::Rejected;
use std::{array, cell, mem};

mod pinned;
mod store;
pub use pinned::Pinned;
pub use store::Store;

pub mod entries;
pub mod external;
pub mod key;
pub mod lookup;
pub mod raw;
pub mod sibling;

struct Written<E>(E);

/// Why no identity can currently be reserved from a slab.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Vacancy {
    /// Usable slots are occupied or reserved, or the physical capacity is zero.
    Full,
    /// The admitted non-wrapping identity domain is permanently exhausted.
    NoIdentity,
}

const _: () = {
    assert!(size_of::<raw::Occupied<'_, u64>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<raw::Occupied<'_, u64>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<slab::raw::Vacant<'_, u64>>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<
            Option<raw::Occupied<'_, u64, (), { u32::MAX }, entries::Exclusive, 1, true, true>>,
        >() == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<raw::Occupied<'_, u64, (), { u32::MAX }, entries::Exclusive, 1, false>>()
            == size_of::<raw::Occupied<'_, u64>>()
    );
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State<B, R> {
    Free,
    Reserved,
    Occupied,
    Busy(B),
    Retired(R),
}

impl<B, R> State<B, R> {
    fn admit(self, index: u32) -> Result<(), lookup::Error<B, R>> {
        match self {
            Self::Occupied => Ok(()),
            Self::Free => Err(lookup::Error::Free { index }),
            Self::Reserved => Err(lookup::Error::Reserved { index }),
            Self::Busy(borrow) => Err(lookup::Error::Busy { index, borrow }),
            Self::Retired(retired) => Err(lookup::Error::Retired { index, retired }),
        }
    }

    fn busy(self) -> Option<B> {
        if const { size_of::<Option<B>>() != 0 }
            && let Self::Busy(busy) = self
        {
            Some(busy)
        } else {
            None
        }
    }

    /// Classifies one admitted slot, retaining the live-borrow witness for its caller.
    fn classify<const MAX: u32, C>(
        self,
        actual: key::Generation<MAX>,
        expected: key::Generation<MAX>,
    ) -> Result<(), key::Observation<MAX, B, R, C>> {
        use key::Observation;

        match self {
            Self::Free => Err(Observation::Free { actual }),
            Self::Reserved => Err(Observation::Reserved { actual }),
            Self::Retired(retired) => Err(Observation::Retired { actual, retired }),
            Self::Busy(borrow) => Err(Observation::Busy { actual, borrow }),
            Self::Occupied if actual != expected => Err(Observation::Generation { actual }),
            Self::Occupied => Ok(()),
        }
    }
}

/// One distinct physical slot retained by exclusive iteration.
pub enum Entry<'a, T, Tag = (), const MAX: u32 = { u32::MAX }> {
    Vacant(slab::raw::Vacant<'a, T, Tag, MAX, entries::Exclusive, 1, false>),
    Occupied(raw::Occupied<'a, T, Tag, MAX, entries::Exclusive, 1, false>),
}

pub enum Lodged<O, P, L> {
    Occupied(O),
    Parked(P, L),
}

type Held<'a, T, Tag, const MAX: u32, const RECYCLE: bool, L> = Lodged<
    raw::Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE, L>>,
    raw::Parked<'a, T, Tag, MAX, entries::Exclusive<RECYCLE, L>>,
    L,
>;

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq>
    Held<'a, T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    pub fn at(
        owner: &'a mut Store<T, Tag, MAX, 1, entries::Exclusive<RECYCLE, L>>,
        index: u32,
    ) -> Option<Self> {
        let (live, mark) = raw::Parked::<T, Tag, MAX, _>::seen(&owner.core, index)?;
        let held = raw::Occupied::new(live);
        Some(match mark {
            None => Lodged::Occupied(held),
            Some(mark) => Lodged::Parked(raw::Parked(held), mark),
        })
    }
}

type Lookup<T, Tag, const MAX: u32, M, I = u32> = Result<
    T,
    Rejected<
        key::Handle<Tag, MAX, I>,
        key::Observation<
            MAX,
            <M as entries::Mode>::Busy,
            <<M as entries::Mode>::Cycle as cycle::Policy>::Retired,
        >,
    >,
>;

/// Heap-allocated slot storage constructed eagerly; the default policy.
pub struct Heap;

/// Slot storage carried inline by its owner with a const slot count.
pub struct Inline<const N: usize>;

/// Heap-allocated slot storage constructed on first use.
pub struct Lazy;

/// Where and when one slab constructs its slots.
pub trait Storage: entries::Sealed {
    const LAZY: bool = false;

    /// The slot plane of this storage policy.
    type Plane<T, const MAX: u32, M: entries::Mode>: Plane<T, MAX, M>;
}

impl Storage for Heap {
    type Plane<T, const MAX: u32, M: entries::Mode> = raw::Slots<T, MAX, M, ()>;
}

impl<const N: usize> Storage for Inline<N> {
    type Plane<T, const MAX: u32, M: entries::Mode> = InlineEager<N, T, MAX, M>;
}

impl entries::Sealed for Heap {}

impl<const N: usize> entries::Sealed for Inline<N> {}

impl Storage for Lazy {
    const LAZY: bool = true;

    type Plane<T, const MAX: u32, M: entries::Mode> = raw::Slots<T, MAX, M, cell::Cell<u32>>;
}

impl entries::Sealed for Lazy {}

type Slot<T, const MAX: u32, M> = crate::depot::raw::SlabSlot<
    T,
    <<M as entries::Mode>::Cycle as cycle::Policy>::Stored<MAX>,
    <M as entries::Mode>::Busy,
    <<M as entries::Mode>::Cycle as cycle::Policy>::Retired,
>;

type Shape<T, const MAX: u32, M> = crate::depot::raw::SlabCapacity<
    T,
    <<M as entries::Mode>::Cycle as cycle::Policy>::Stored<MAX>,
    <M as entries::Mode>::Busy,
    <<M as entries::Mode>::Cycle as cycle::Policy>::Retired,
>;

/// One inline extent whose every slot is constructed with the storage.
pub struct InlineEager<const N: usize, T, const MAX: u32, M: entries::Mode> {
    slots: [Slot<T, MAX, M>; N],
    cells: [cell::Cell<mem::MaybeUninit<u32>>; N],
}

impl<const N: usize, T, const MAX: u32, M: entries::Mode> InlineEager<N, T, MAX, M> {
    pub(in crate::depot::arena::slab) fn inline<const PARTITIONS: usize>() -> Self {
        const { assert!(N <= u32::MAX as usize, "inline slot count") };
        let _ = const { key::Generation::<MAX>::MIN };
        let epoch: <M::Cycle as cycle::Policy>::Stored<MAX> = Default::default();
        Self {
            slots: array::from_fn(|index| {
                raw::Core::<T, MAX, M, PARTITIONS>::slot(index, N, epoch)
            }),
            cells: [const { cell::Cell::new(mem::MaybeUninit::uninit()) }; N],
        }
    }
}

impl<const N: usize, T, const MAX: u32, M: entries::Mode> Plane<T, MAX, M>
    for InlineEager<N, T, MAX, M>
{
    fn count(&self) -> capacity::Count {
        capacity::Count::new(N as u32)
    }

    fn tail(&self) -> &[cell::Cell<mem::MaybeUninit<u32>>] {
        &self.cells
    }

    fn as_ref(&self) -> &[Slot<T, MAX, M>] {
        &self.slots
    }
}

/// The exact slots and construction state retained by one sealed storage policy.
pub trait Plane<T, const MAX: u32, M: entries::Mode>: Sized + entries::Sealed {
    fn count(&self) -> capacity::Count;

    /// Heap planes retain their permanent retirement count in allocation metadata.
    fn retired(&self) -> Option<&cell::Cell<u32>> {
        None
    }

    /// The dense position plane; only the owner's live prefix is guaranteed initialized.
    fn tail(&self) -> &[cell::Cell<mem::MaybeUninit<u32>>];

    /// Every constructed slot of this plane, in storage order.
    fn as_ref(&self) -> &[Slot<T, MAX, M>];

    /// The number of slots constructed so far.
    fn built(&self) -> u32 {
        self.count().raw()
    }

    /// Constructs the next lazy slot; returns `None` for a complete or eager plane.
    fn push(&self, _: Slot<T, MAX, M>) -> Option<links::Index> {
        None
    }

    fn capacity(&self) -> usize {
        self.count().get()
    }

    fn get(&self, index: u32) -> Option<&Slot<T, MAX, M>> {
        self.as_ref().get(index as usize)
    }
}

/// The slot operations of one heap plane: an extent allocated before its slots.
pub trait HeapPlane<T, const MAX: u32, M: entries::Mode>: Plane<T, MAX, M> {
    /// Allocates the complete extent under its fixed slot construction policy.
    fn try_alloc<const N: usize>(cap: capacity::Count) -> Result<Self, alloc::Error>;
}

impl<const N: usize, T, const MAX: u32, M: entries::Mode> entries::Sealed
    for InlineEager<N, T, MAX, M>
{
}
