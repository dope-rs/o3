use crate::alloc;
use crate::mem::Rejected;
use std::{array, cell, convert, marker, mem, pin::Pin, slice};

use cycle::Policy;

use crate::depot::{
    arena::slab::{self, key::cycle},
    capacity,
    capacity::Physical,
    index::{Initialized, Unborrowed},
    queue::links,
};

pub mod entries;
pub mod external;
pub mod key;
pub mod lookup;
pub mod raw;

mod entry;
pub use entry::{anchor::Anchor, occupied::Occupied};

/// Why no identity can currently be reserved from a slab.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Vacancy {
    /// Usable slots are occupied or reserved, or the physical capacity is zero.
    Full,
    /// The admitted non-wrapping identity domain is permanently exhausted.
    IdentityExhausted,
}

impl<T, Tag, const MAX: u32, const PARTITIONS: usize> Store<T, Tag, MAX, false, PARTITIONS> {
    /// Reserves every slot and dense index entry transactionally.
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: entries::Core::try_new(cap)?,
            tag: marker::PhantomData,
        })
    }
}

/// Slot storage whose initialized values remain pinned at their original addresses.
pub struct Pinned<
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    const RECYCLE: bool = false,
    const PARTITIONS: usize = 1,
    S = slab::Heap,
> where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    pub(in crate::depot) core: entries::Core<T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS, S>,
    _pin: marker::PhantomPinned,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, S>
    Pinned<T, Tag, MAX, RECYCLE, PARTITIONS, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
    S::Plane<T, MAX, entries::Exclusive<RECYCLE>>:
        slab::HeapPlane<T, MAX, entries::Exclusive<RECYCLE>>,
{
    /// Allocates one pinned heap extent under its slot initialization policy.
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: entries::Core::try_new(cap)?,
            _pin: marker::PhantomPinned,
            tag: marker::PhantomData,
        })
    }
}

impl<T, Tag, const MAX: u32, const PARTITIONS: usize, const N: usize> Default
    for Pinned<T, Tag, MAX, false, PARTITIONS, slab::Inline<N>>
{
    /// Builds the complete inline slot plane without allocating.
    fn default() -> Self {
        Self {
            core: entries::Core::new(),
            _pin: marker::PhantomPinned,
            tag: marker::PhantomData,
        }
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, S>
    Pinned<T, Tag, MAX, RECYCLE, PARTITIONS, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    pub fn capacity(&self) -> usize {
        self.core.slots.capacity()
    }

    pub fn is_full(&self) -> bool {
        self.core.is_full()
    }

    pub fn vacant(
        self: Pin<&mut Self>,
    ) -> Option<slab::Anchor<'_, T, Tag, MAX, RECYCLE, PARTITIONS, S>> {
        let store = self.into_ref().get_ref();
        // SAFETY: the retained store came from this exclusive pinned loan.
        Some(unsafe { slab::Anchor::pinned(store.core.free()?) })
    }

    pub fn anchor(
        self: Pin<&mut Self>,
        parts: key::Parts<MAX>,
    ) -> Option<slab::raw::Anchored<'_, T, Tag, MAX, RECYCLE, PARTITIONS, S>> {
        let store = self.into_ref().get_ref();
        let entry = entries::Occupied::key(&store.core, parts.index(), parts.generation())?;
        // SAFETY: this live slot is borrowed from the original pinned store.
        Some(unsafe { slab::raw::Anchored::pinned(entry.take()) })
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize>
    slab::Store<T, Tag, MAX, RECYCLE, PARTITIONS>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn capacity(&self) -> usize {
        self.core.slots.capacity()
    }

    /// Nonretired slots, including occupied slots and unpublished reservations.
    pub fn remaining(&self) -> capacity::Count {
        self.core.remaining()
    }

    pub fn len(&self) -> capacity::Count {
        self.core.len()
    }

    pub fn is_full(&self) -> bool {
        self.core.is_full()
    }

    /// Checks temporary or permanent admission without reserving a slot.
    pub fn try_ready(&self) -> Result<(), Vacancy> {
        if self.core.is_full() {
            Err(self.core.refusal())
        } else {
            Ok(())
        }
    }

    pub fn insert(&mut self, value: T) -> Result<key::Handle<Tag, MAX>, T> {
        let Some(pending) = self.core.free() else {
            return Err(value);
        };
        Ok(slab::raw::Vacant::<_, Tag, MAX, _, PARTITIONS>::new(pending).insert(value))
    }

    /// Borrows occupied values in physical slot order from this exact shared owner.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        (0..self.capacity()).filter_map(|index| {
            entries::Occupied::at(&self.core, index as u32).map(entries::Occupied::read)
        })
    }

    pub fn try_get_ptr(
        &self,
        key: key::Handle<Tag, MAX>,
    ) -> Result<
        *mut T,
        Rejected<
            key::Handle<Tag, MAX>,
            key::Observation<MAX, convert::Infallible, <cycle::Mode<RECYCLE> as Policy>::Retired>,
        >,
    > {
        let entry = entries::Occupied::try_key(&self.core, key)?;
        // SAFETY: full key validation retains this exact initialized payload.
        Ok(unsafe { entry.slot.value_ptr() })
    }

    pub fn remove(&mut self, key: key::Handle<Tag, MAX>) -> Option<T> {
        let entry = entries::Occupied::key(&self.core, key.index(), key.generation())?;
        Some(entry.take().remove())
    }
}

const _: () = {
    assert!(size_of::<slab::Occupied<'_, u64>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<slab::Occupied<'_, u64>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<slab::raw::Vacant<'_, u64>>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<
            Option<slab::Occupied<'_, u64, (), { u32::MAX }, entries::Exclusive, 1, true, true>>,
        >() == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<slab::Occupied<'_, u64, (), { u32::MAX }, entries::Exclusive, 1, false>>()
            == size_of::<slab::Occupied<'_, u64>>()
    );
};

/// A branded exclusive slab owner with an explicit generation policy.
pub struct Store<
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    const RECYCLE: bool = false,
    const PARTITIONS: usize = 1,
> where
    cycle::Mode<RECYCLE>: Policy,
{
    pub(in crate::depot::arena::slab) core:
        entries::Core<T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS>,
    pub(in crate::depot::arena::slab) tag: marker::PhantomData<fn() -> Tag>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State<B, R> {
    Free,
    Reserved,
    Occupied,
    Busy(B),
    Retired(R),
}

impl<B, R> State<B, R> {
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

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize>
    slab::Store<T, Tag, MAX, RECYCLE, PARTITIONS>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// Consumes an initialized-slot proof without repeating its lookup.
    pub fn value<P>(
        live: crate::depot::raw::Proof<
            (
                &'a slab::Store<T, Tag, MAX, RECYCLE, PARTITIONS>,
                links::Index,
            ),
            Initialized<P>,
        >,
    ) -> &'a T {
        let (owner, index) = live.into_inner();
        // SAFETY: the original initialized proof retains this shared owner loan.
        unsafe { owner.core.read(index) }
    }
}

/// One distinct physical slot retained by exclusive iteration.
pub enum Entry<'a, T, Tag = (), const MAX: u32 = { u32::MAX }> {
    Vacant(slab::raw::Vacant<'a, T, Tag, MAX, entries::Exclusive, 1, false>),
    Occupied(slab::Occupied<'a, T, Tag, MAX, entries::Exclusive, 1, false>),
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize>
    slab::Store<T, Tag, MAX, RECYCLE, PARTITIONS>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn value_ptr<P>(
        live: crate::depot::raw::Proof<(&Self, links::Index), Initialized<P>>,
    ) -> *mut T {
        let (store, index) = live.into_inner();
        unsafe {
            store
                .core
                .slots
                .as_ref()
                .get_unchecked(index.get())
                .value_ptr()
        }
    }

    pub fn discard<P>(live: crate::depot::raw::Proof<(&Self, links::Index), Unborrowed<P>>) {
        let (store, index) = live.into_inner();
        // SAFETY: the original unborrowed proof retains this initialized slot and plane P.
        unsafe { store.core.project(index) }.discard();
    }

    /// Borrows the current value at a physical slot through the owner's shared loan.
    /// Checks occupancy without matching a generation.
    pub fn value_at(&'a self, index: u32) -> Option<&'a T> {
        Some(entries::Occupied::at(&self.core, index)?.read())
    }
}

impl<'a, T, Tag, const MAX: u32> slab::Store<T, Tag, MAX> {
    /// Borrows each usable physical slot once, retaining disjoint entry proofs.
    pub fn entries(&'a mut self) -> impl Iterator<Item = slab::Entry<'a, T, Tag, MAX>> {
        let core = &self.core;
        core.slots
            .as_ref()
            .iter()
            .enumerate()
            .filter_map(move |(index, slot)| {
                match slot.metadata.state.get() {
                    slab::State::Occupied => {
                        Some(slab::Entry::Occupied(slab::Occupied::new(entries::Entry {
                            core,
                            slot,
                        })))
                    }
                    slab::State::Free => {
                        // SAFETY: this unique visit proved the original slot's free membership.
                        let free = unsafe { entries::Free::new(core, slot, index as u32) };
                        Some(slab::Entry::Vacant(slab::raw::Vacant::new(free.take())))
                    }
                    slab::State::Reserved | slab::State::Retired(()) => None,
                }
            })
    }
}

impl<'a, T, Tag, const MAX: u32> slab::Store<T, Tag, MAX> {
    pub(in crate::depot) fn contains(proof: PhysicalSlot<'a, T, Tag, MAX>) -> bool {
        let (source, key) = proof.into_inner();
        let slots = source.core.slots.as_ref();
        // SAFETY: the retained bound selects this eager owner's initialized extent.
        let slot = unsafe { slots.get_unchecked(key.index() as usize) };
        slot.metadata.state.get() == slab::State::Occupied
            && slot.metadata.generation.get() == key.generation()
    }
}

type PhysicalSlot<'a, T, Tag, const MAX: u32> =
    crate::depot::raw::Proof<(&'a slab::Store<T, Tag, MAX>, key::Handle<Tag, MAX>), Physical>;

impl<T, Tag, const MAX: u32> slab::Cell<T, Tag, MAX, false> {
    /// Reserves every slot and dense index entry transactionally.
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: entries::Core::try_new(cap)?,
            tag: marker::PhantomData,
        })
    }
}

impl<T, Tag, const MAX: u32> slab::Cell<T, Tag, MAX, true> {
    pub(in crate::depot::arena::slab) fn try_new(
        cap: capacity::Count,
    ) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: entries::Core::try_new(cap)?,
            tag: marker::PhantomData,
        })
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool> slab::Cell<T, Tag, MAX, RECYCLE>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn capacity(&self) -> usize {
        self.core.slots.capacity()
    }

    /// Nonretired slots, including occupied slots and unpublished reservations.
    pub fn remaining(&self) -> capacity::Count {
        self.core.remaining()
    }

    pub fn len(&self) -> capacity::Count {
        self.core.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == capacity::Count::EMPTY
    }

    pub fn is_full(&self) -> bool {
        self.core.is_full()
    }

    pub fn vacancy(
        &self,
    ) -> Option<slab::raw::Vacant<'_, T, Tag, MAX, entries::Interior<RECYCLE>>> {
        Some(slab::raw::Vacant::new(self.core.free()?))
    }

    /// Reserves a slot or preserves the exact temporary or permanent refusal.
    pub fn try_vacancy(
        &self,
    ) -> Result<slab::raw::Vacant<'_, T, Tag, MAX, entries::Interior<RECYCLE>>, slab::Vacancy> {
        self.vacancy().ok_or_else(|| self.core.refusal())
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool> slab::Cell<T, Tag, MAX, RECYCLE>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn entry(
        &'a self,
        parts: key::Parts<MAX>,
    ) -> Option<slab::Occupied<'a, T, Tag, MAX, entries::Interior<RECYCLE>>> {
        let entry = entries::Occupied::key(&self.core, parts.index(), parts.generation())?;
        Some(slab::Occupied::new(entry.take()))
    }

    pub fn try_entry(&'a self, key: key::Handle<Tag, MAX>) -> Lookup<'a, T, Tag, MAX, RECYCLE> {
        Ok(slab::Occupied::new(
            entries::Occupied::try_key(&self.core, key)?.take(),
        ))
    }

    pub fn entry_at(
        &'a self,
        index: u32,
    ) -> Option<slab::Occupied<'a, T, Tag, MAX, entries::Interior<RECYCLE>>> {
        let entry = entries::Occupied::at(&self.core, index)?;
        Some(slab::Occupied::new(entry.take()))
    }
}

/// A branded slab owner with dynamically checked interior access.
pub struct Cell<T, Tag = (), const MAX: u32 = { u32::MAX }, const RECYCLE: bool = false>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub(in crate::depot) core: entries::Core<T, MAX, entries::Interior<RECYCLE>>,
    pub(in crate::depot::arena::slab) tag: marker::PhantomData<fn() -> Tag>,
}

impl<T, Tag, const MAX: u32> Cell<T, Tag, MAX, false> {
    pub fn value_ptr<P>(
        proof: crate::depot::raw::Proof<(&Self, links::Index), Initialized<P>>,
    ) -> *mut T {
        let (owner, index) = proof.into_inner();
        let slots = owner.core.slots.as_ref();
        // SAFETY: the original initialized proof retains this slot in the same owner.
        unsafe { slots.get_unchecked(index.get()).value_ptr() }
    }
}

type Lookup<'a, T, Tag, const MAX: u32, const RECYCLE: bool> = Result<
    slab::Occupied<'a, T, Tag, MAX, entries::Interior<RECYCLE>>,
    Rejected<
        key::Handle<Tag, MAX>,
        key::Observation<MAX, (), <cycle::Mode<RECYCLE> as Policy>::Retired>,
    >,
>;

impl<'a, T, Tag, const MAX: u32> slab::Cell<T, Tag, MAX, false> {
    /// Admits the original unborrowed slot.
    pub fn from_live<P>(
        live: crate::depot::raw::Proof<(&'a Self, links::Index), Unborrowed<P>>,
    ) -> slab::Occupied<'a, T, Tag, MAX, entries::Interior> {
        let (owner, index) = live.into_inner();
        // SAFETY: the retained unborrowed predicate names this exact initialized slot.
        let slot = unsafe { owner.core.slots.as_ref().get_unchecked(index.get()) };
        let entry = entries::Occupied {
            core: &owner.core,
            slot,
        };
        slab::Occupied::new(entry.take())
    }
}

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
    type Plane<T, const MAX: u32, M: entries::Mode> = HeapEager<T, MAX, M>;
}

impl<const N: usize> Storage for Inline<N> {
    type Plane<T, const MAX: u32, M: entries::Mode> = InlineEager<N, T, MAX, M>;
}

impl entries::Sealed for Heap {}

impl<const N: usize> entries::Sealed for Inline<N> {}

impl Storage for Lazy {
    const LAZY: bool = true;

    type Plane<T, const MAX: u32, M: entries::Mode> = HeapLazy<T, MAX, M>;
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

type Prepared<T, const MAX: u32, M> = crate::alloc::raw::Block<
    Shape<T, MAX, M>,
    cell::Cell<u32>,
    (),
    mem::MaybeUninit<Slot<T, MAX, M>>,
>;

type Ready<T, const MAX: u32, M> =
    crate::alloc::raw::Block<Shape<T, MAX, M>, cell::Cell<u32>, (), Slot<T, MAX, M>>;

/// One allocated extent whose every slot is constructed with the storage.
pub struct HeapEager<T, const MAX: u32, M: entries::Mode> {
    block: Ready<T, MAX, M>,
}

impl<T, const MAX: u32, M: entries::Mode> HeapPlane<T, MAX, M> for HeapEager<T, MAX, M> {
    fn try_alloc<const N: usize>(cap: capacity::Count) -> Result<Self, alloc::Error> {
        const { assert!(!mem::needs_drop::<Slot<T, MAX, M>>()) };
        let _ = const { key::Generation::<MAX>::MIN };
        let epoch: <M::Cycle as cycle::Policy>::Stored<MAX> = Default::default();
        let extent = crate::depot::raw::SlabCapacity::new(cap)?;
        Ok(Self {
            block: crate::alloc::raw::Uninit::try_from_fn(
                extent,
                cell::Cell::new(0),
                |index| {
                    let links = entries::Core::<T, MAX, M, N>::links(index as u32, cap.get());
                    crate::depot::raw::SlabSlot::free(epoch, links.next, links.prev)
                },
                |_| cell::Cell::new(mem::MaybeUninit::uninit()),
            )?,
        })
    }
}

impl<T, const MAX: u32, M: entries::Mode> Plane<T, MAX, M> for HeapEager<T, MAX, M> {
    fn retired(&self) -> Option<&cell::Cell<u32>> {
        Some(&self.block.state)
    }

    fn count(&self) -> capacity::Count {
        self.block.extent().count
    }

    fn tail(&self) -> &[cell::Cell<mem::MaybeUninit<u32>>] {
        self.block.tail()
    }

    fn as_ref(&self) -> &[Slot<T, MAX, M>] {
        self.block.as_ref()
    }
}

/// One allocated extent whose slots are constructed on first use.
pub struct HeapLazy<T, const MAX: u32, M: entries::Mode> {
    block: Prepared<T, MAX, M>,
    built: cell::Cell<u32>,
}

impl<T, const MAX: u32, M: entries::Mode> HeapPlane<T, MAX, M> for HeapLazy<T, MAX, M> {
    fn try_alloc<const N: usize>(cap: capacity::Count) -> Result<Self, alloc::Error> {
        let _ = const { key::Generation::<MAX>::MIN };
        let extent = crate::depot::raw::SlabCapacity::new(cap)?;
        Ok(Self {
            block: crate::alloc::raw::Uninit::try_fill(extent, cell::Cell::new(0), |_| {
                (
                    mem::MaybeUninit::uninit(),
                    cell::Cell::new(mem::MaybeUninit::uninit()),
                )
            })?,
            built: cell::Cell::new(0),
        })
    }
}

impl<T, const MAX: u32, M: entries::Mode> Plane<T, MAX, M> for HeapLazy<T, MAX, M> {
    fn retired(&self) -> Option<&cell::Cell<u32>> {
        Some(&self.block.state)
    }

    fn count(&self) -> capacity::Count {
        self.block.extent().count
    }

    fn tail(&self) -> &[cell::Cell<mem::MaybeUninit<u32>>] {
        self.block.tail()
    }

    fn as_ref(&self) -> &[Slot<T, MAX, M>] {
        // SAFETY: construction wrote every slot below the built prefix of this
        // allocation, which stays live for this shared borrow.
        unsafe { slice::from_raw_parts(self.block.as_ptr().cast(), self.built() as usize) }
    }

    fn built(&self) -> u32 {
        self.built.get()
    }

    fn push(&self, slot: Slot<T, MAX, M>) -> Option<&Slot<T, MAX, M>> {
        let index = self.built();
        if index as usize >= self.capacity() {
            return None;
        }
        // SAFETY: this new slot is in bounds and outside every published prefix.
        // The allocation pointer writes only this slot without borrowing its neighbors.
        let slot = unsafe { (&mut *self.block.as_ptr().add(index as usize)).write(slot) };
        self.built.set(index + 1);
        Some(slot)
    }
}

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
                let links = entries::Core::<T, MAX, M, PARTITIONS>::links(index as u32, N);
                crate::depot::raw::SlabSlot::free(epoch, links.next, links.prev)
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
    fn push(&self, _: Slot<T, MAX, M>) -> Option<&Slot<T, MAX, M>> {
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

impl<T, const MAX: u32, M: entries::Mode> entries::Sealed for HeapEager<T, MAX, M> {}
impl<T, const MAX: u32, M: entries::Mode> entries::Sealed for HeapLazy<T, MAX, M> {}
impl<const N: usize, T, const MAX: u32, M: entries::Mode> entries::Sealed
    for InlineEager<N, T, MAX, M>
{
}
