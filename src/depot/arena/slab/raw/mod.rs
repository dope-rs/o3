use crate::base::num::Step;
use crate::depot::{
    self,
    arena::slab::{
        self, Plane, entries, external,
        key::{self, cycle, cycle::Policy},
    },
    capacity,
    index::{Initialized, Unborrowed},
    queue::links,
};
use std::{marker, mem, mem::MaybeUninit, ops, pin::Pin, ptr};

mod core;
mod entry;
mod occupied;
mod packed;
mod parked;
mod position;
mod slots;

pub(in crate::depot) use core::Core;
pub(in crate::depot) use entry::Entry;
pub use occupied::Occupied;
pub use packed::Packed;
pub use parked::Parked;
pub(in crate::depot::arena::slab) use position::Free;
pub use position::Position;
pub use slots::Slots;

type Live<'a, T, Tag, const MAX: u32, M, const N: usize, P> =
    depot::raw::Proof<(&'a mut slab::Store<T, Tag, MAX, N, M>, links::Index), Initialized<P>>;

type Split<'a, T, Tag, const MAX: u32, const N: usize> = slab::Lookup<
    (
        Vacant<'a, T, Tag, MAX, entries::Exclusive, N, false>,
        Occupied<'a, T, Tag, MAX, entries::Exclusive, N, false>,
    ),
    Tag,
    MAX,
    entries::Exclusive,
>;

/// One unissued physical reservation.
pub struct Vacant<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    M: entries::Mode = entries::Exclusive,
    const N: usize = 1,
    const ROOT: bool = true,
    const ISSUED: bool = false,
    const SHARED: bool = false,
> {
    pub(in crate::depot) entry: slab::raw::Entry<'a, T, MAX, M, N, slab::Heap, false, ISSUED>,
    tag: marker::PhantomData<fn() -> Tag>,
}

/// An unissued reservation whose original store is retained by its enclosing owner.
#[must_use = "keep the reservation with its original store"]
pub struct Detached<V>(links::Index, marker::PhantomData<V>);

type Unissued<'a, T, Tag, const MAX: u32> =
    Vacant<'a, T, Tag, MAX, entries::Exclusive, 1, false, false, true>;

impl<'a, T, Tag, const MAX: u32> Detached<Unissued<'a, T, Tag, MAX>> {
    pub fn new(slot: Unissued<'a, T, Tag, MAX>) -> Self {
        Self(Position::recover(slot.entry).index(), marker::PhantomData)
    }

    /// # Safety
    /// `owner` must be the original store of this still exclusively reserved position.
    pub unsafe fn attach(self, owner: &'a slab::Store<T, Tag, MAX>) -> Unissued<'a, T, Tag, MAX> {
        Vacant::new(unsafe { Entry::new(&owner.core, self.0) })
    }
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    M: entries::Mode,
    const N: usize,
    const ROOT: bool,
    const ISSUED: bool,
    const SHARED: bool,
> Vacant<'a, T, Tag, MAX, M, N, ROOT, ISSUED, SHARED>
{
    pub(in crate::depot::arena::slab) fn new(
        entry: slab::raw::Entry<'a, T, MAX, M, N, slab::Heap, false, ISSUED>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn index(&self) -> links::Index {
        self.entry.index()
    }
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    M: entries::Mode,
    const N: usize,
    const ROOT: bool,
    const SHARED: bool,
> Vacant<'a, T, Tag, MAX, M, N, ROOT, false, SHARED>
{
    pub fn insert(self, value: T) -> key::Handle<Tag, MAX> {
        let key = key::Handle::new(self.entry.index().raw(), self.entry.generation());
        self.entry.install::<false>(value);
        key
    }

    pub fn uninit(&mut self) -> &mut mem::MaybeUninit<T> {
        self.entry.uninit()
    }
}

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Vacant<'a, T, Tag, MAX, M, N, ROOT, false, false>
{
    pub fn stage(self, value: T) -> Occupied<'a, T, Tag, MAX, M, N, ROOT, true> {
        self.entry.install::<true>(value).occupied(self.tag)
    }
}

impl<'a, T, Tag, const MAX: u32> TryFrom<&'a slab::Store<T, Tag, MAX, 1, entries::Interior>>
    for Vacant<'a, T, Tag, MAX, entries::Interior>
{
    type Error = slab::Vacancy;

    fn try_from(
        owner: &'a slab::Store<T, Tag, MAX, 1, entries::Interior>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::new(owner.core.try_free()?))
    }
}

impl<'a, T, Tag, const MAX: u32> Vacant<'a, T, Tag, MAX, entries::Interior> {
    pub fn reserve(self) -> Vacant<'a, T, Tag, MAX, entries::Interior, 1, true, true> {
        Vacant::new(self.entry.issue())
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize> Vacant<'a, T, Tag, MAX, entries::Exclusive, N> {
    pub fn try_new(owner: &'a mut slab::Store<T, Tag, MAX, N>) -> Result<Self, slab::Vacancy> {
        Ok(Self::new(owner.core.try_free()?))
    }

    pub fn at(owner: &'a mut slab::Store<T, Tag, MAX, N>, index: u32) -> Option<Self> {
        Some(Self::new(owner.core.at(index)?))
    }

    pub fn in_range(
        owner: &'a mut slab::Store<T, Tag, MAX, N>,
        range: ops::Range<u32>,
    ) -> Option<Self> {
        Some(Self::new(owner.core.in_range(range)?))
    }

    pub fn try_split(self, key: key::Handle<Tag, MAX>) -> Split<'a, T, Tag, MAX, N> {
        let entry = slab::raw::Position::try_key(self.entry.core(), key)?;
        Ok((Vacant::new(self.entry), Occupied::new(entry)))
    }
}

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Vacant<'a, T, Tag, MAX, M, N, ROOT, true>
{
    pub fn key(&self) -> key::Handle<Tag, MAX> {
        key::Handle::new(self.entry.index().raw(), self.entry.generation())
    }

    pub fn occupy(self, value: T) -> Occupied<'a, T, Tag, MAX, M, N, ROOT> {
        self.entry.install::<false>(value).occupied(self.tag)
    }
}

const _: () = {
    assert!(
        size_of::<Vacant<'_, u64, (), { u32::MAX }, entries::Exclusive, 1, true, true>>()
            == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<Option<Vacant<'_, u64, (), { u32::MAX }, entries::Exclusive, 1, true, true>>>()
            == 2 * size_of::<usize>()
    );
};

impl<'a, T, Tag, const MAX: u32, const N: usize>
    Vacant<'a, T, Tag, MAX, entries::Exclusive, N, false, false, true>
{
    pub fn try_reserve(owner: &'a slab::Store<T, Tag, MAX, N>) -> Result<Self, slab::Vacancy> {
        Ok(Self::new(owner.core.try_free()?))
    }

    pub fn publish(proof: depot::raw::Proof<Self, Initialized<T>>) -> key::Handle<Tag, MAX> {
        slab::Written(proof.into_inner().entry).publish_key().0
    }
}
impl<'a, T, Tag, const MAX: u32>
    Vacant<'a, T, Tag, MAX, entries::Exclusive, 1, false, false, true>
{
    /// # Safety
    /// This unchanged owner has a free slot; no lookup may borrow or publish the reservation.
    pub unsafe fn claim(owner: &'a slab::Store<T, Tag, MAX>) -> Self {
        let head = &owner.core.heads[0];
        // SAFETY: the original owner's nonempty head proves the index is not the sentinel.
        let index = unsafe { links::Index::new_raw(head.get()) };
        Self::new(unsafe { Free::take_head(&owner.core, head, index) })
    }
}
impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq>
    Vacant<'a, T, Tag, MAX, entries::Exclusive<RECYCLE, L>>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// # Safety
    /// `index` is this unchanged owner's `next()`.
    pub unsafe fn from_next(
        owner: &'a mut slab::Store<T, Tag, MAX, 1, entries::Exclusive<RECYCLE, L>>,
        index: links::Index,
    ) -> Self {
        Self::new(unsafe { Free::take_head(&owner.core, &owner.core.heads[0], index) })
    }
}

/// One physical slot retaining its original pinned owner loan and initialization phase.
pub struct Anchored<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    const RECYCLE: bool = false,
    const N: usize = 1,
    S: slab::Storage = slab::Heap,
    const LIVE: bool = true,
> where
    cycle::Mode<RECYCLE>: Policy,
{
    entry: slab::raw::Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, LIVE, false>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Anchored<'a, T, Tag, MAX, RECYCLE, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    pub fn at(
        owner: Pin<&'a mut slab::Pinned<T, Tag, MAX, RECYCLE, N, S>>,
        parts: key::Parts<MAX>,
    ) -> Option<Self> {
        let core = &owner.into_ref().get_ref().core;
        let entry = Position::key(core, parts)?;
        Some(Self {
            entry: entry.take(),
            tag: marker::PhantomData,
        })
    }

    pub fn get(&self) -> &T {
        self.entry.value()
    }

    pub fn value(&mut self) -> Pin<&mut T> {
        // SAFETY: the occupied slot retains the value at its final address.
        unsafe { Pin::new_unchecked(self.entry.value_mut()) }
    }

    pub fn into_value(self) -> Pin<&'a mut T> {
        // SAFETY: the original exclusive pinned owner loan outlives this projection.
        unsafe { Pin::new_unchecked(self.entry.into_mut()) }
    }

    pub fn discard(self) {
        self.entry.issue();
    }

    /// # Safety
    /// This pinned value's destruction is complete and no value borrow remains.
    pub unsafe fn release(self) {
        unsafe { self.entry.release() };
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Anchored<'a, T, Tag, MAX, RECYCLE, N, S, false>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    pub fn vacant(owner: Pin<&'a mut slab::Pinned<T, Tag, MAX, RECYCLE, N, S>>) -> Option<Self> {
        Some(Self {
            entry: owner.into_ref().get_ref().core.free()?,
            tag: marker::PhantomData,
        })
    }

    pub fn index(&self) -> u32 {
        self.entry.index().raw()
    }

    pub fn occupy(
        self,
        value: T,
    ) -> (
        key::Handle<Tag, MAX>,
        Anchored<'a, T, Tag, MAX, RECYCLE, N, S>,
    ) {
        let key = key::Handle::new(self.entry.index().raw(), self.entry.generation());
        let entry = self.entry.install::<false>(value);
        (
            key,
            Anchored {
                entry,
                tag: self.tag,
            },
        )
    }
}

/// The admitted physical row, its dense prefix and the free-list owner.
pub struct Retirement<
    'a,
    T,
    const MAX: u32 = { u32::MAX },
    M: entries::Mode = entries::Exclusive,
    const N: usize = 1,
    S: slab::Storage = slab::Heap,
    const LIVE: bool = true,
> {
    core: &'a Core<T, MAX, M, N, S>,
    index: links::Index,
    slot: &'a slab::Slot<T, MAX, M>,
}

impl<'a, T, const MAX: u32, const N: usize>
    Retirement<'a, T, MAX, entries::Exclusive, N, slab::Heap, true>
{
    pub fn from_live<Tag, P>(
        proof: depot::raw::Proof<(&'a slab::Store<T, Tag, MAX, N>, links::Index), Unborrowed<P>>,
    ) -> Self {
        let (owner, index) = proof.into_inner();
        // SAFETY: the consumed proof retains the initialized slot without a live borrow.
        Self::new(&unsafe { Position::new(&owner.core, index) })
    }

    pub fn get_mut(&mut self) -> &mut T {
        // SAFETY: this live position retains the exclusive loan.
        unsafe { &mut *self.slot.value_ptr() }
    }

    pub fn discard(self) {
        // SAFETY: the unborrowed proof transfers destruction and recycling.
        unsafe { self.finish::<true>() }
    }
}

impl<T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Retirement<'_, T, MAX, M, N, S, true>
{
    /// # Safety
    /// The caller exclusively owns the unpinned live value and its retirement. No loan remains.
    pub(in crate::depot) unsafe fn take(self) -> T {
        // SAFETY: this live loan owns the value; detach transfers only physical retirement.
        let value = unsafe { self.slot.take_value() };
        // SAFETY: the value was transferred and no payload borrow survives.
        unsafe { self.recycle::<true>() };
        value
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const LIVE: bool>
    Retirement<'a, T, MAX, M, N, S, LIVE>
{
    pub(in crate::depot::arena::slab) fn new(
        position: &Position<'a, T, MAX, M, N, S, LIVE>,
    ) -> Self {
        Self {
            core: position.core(),
            index: position.index(),
            slot: position.slot(),
        }
    }

    // SAFETY: this operation owns the slot and any remaining payload destruction.
    unsafe fn finish<const ISSUED: bool>(self) {
        if ISSUED && LIVE {
            unsafe { self.slot.drop_value() };
        }
        unsafe { self.recycle::<ISSUED>() };
    }

    // SAFETY: this member is live and this operation owns its removal.
    unsafe fn unlink(&self) {
        let core = self.core;
        let plane = &core.slots;
        let pos = self.slot.metadata.position.get();
        let tail = core.live.get().raw().wrapping_sub(1);
        if pos != tail {
            let dense = plane.tail();
            // SAFETY: both positions belong to the initialized prefix; last is its original slot.
            unsafe {
                let last = dense.get_unchecked(tail as usize).get().assume_init();
                dense
                    .get_unchecked(pos as usize)
                    .set(MaybeUninit::new(last));
                plane
                    .as_ref()
                    .get_unchecked(last as usize)
                    .metadata
                    .position
                    .set(pos);
            }
        }
        core.live.set(capacity::Count::new(tail));
    }

    // SAFETY: this operation owns retirement; the payload and its loans have ended.
    unsafe fn recycle<const ISSUED: bool>(self) {
        let slot = self.slot;
        if ISSUED {
            if LIVE {
                unsafe { self.unlink() };
            }
            match <M::Cycle as Policy>::next::<MAX>(slot.metadata.generation.get()) {
                Ok(epoch) => slot.metadata.generation.set(epoch),
                Err(retired) => {
                    slot.metadata.state.set(slab::State::Retired(retired));
                    if let Some(count) = self.core.slots.retired() {
                        count.set(count.get().wrapping_add(1));
                    }
                    return;
                }
            }
        }
        let index = self.index.raw();
        let head = self.core.partition(index).replace(index);
        // SAFETY: this non-value slot and the previous free head belong to this chain.
        unsafe {
            slot.set_links(depot::raw::SlabLinks {
                next: head,
                prev: links::Index::END,
            });
            slot.metadata.state.set(slab::State::Free);
            if head != links::Index::END {
                self.core
                    .slots
                    .as_ref()
                    .get_unchecked(head as usize)
                    .set_prev(index);
            }
        }
    }
}

impl<T, G: Step>
    Retirement<'_, external::Stamped<T, G>, 1, entries::Exclusive<true>, 1, slab::Lazy, true>
{
    pub(in crate::depot::arena::slab) fn payload(
        slot: &slab::Slot<external::Stamped<T, G>, 1, entries::Exclusive<true>>,
    ) -> *mut T {
        // SAFETY: the original pinned allocation retains the complete stamped payload.
        unsafe { ptr::addr_of_mut!((*slot.value_ptr()).value) }
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        Self::payload(self.slot)
    }

    /// # Safety
    /// T's destruction is complete and no value borrow or pin obligation remains.
    pub unsafe fn release(self) {
        unsafe { self.recycle::<true>() };
    }
}
