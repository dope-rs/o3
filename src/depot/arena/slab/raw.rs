use crate::mem::Rejected;
use std::{convert, marker, mem, ops, pin::Pin};

use crate::depot::{
    arena::slab::{
        self, entries,
        key::{self, cycle, cycle::Policy},
    },
    queue::links,
};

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
> {
    pub(in crate::depot) entry: entries::Entry<'a, T, MAX, M, N, slab::Heap, false, ISSUED>,
    tag: marker::PhantomData<fn() -> Tag>,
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
> Vacant<'a, T, Tag, MAX, M, N, ROOT, ISSUED>
{
    pub(in crate::depot::arena::slab) fn new(
        entry: entries::Entry<'a, T, MAX, M, N, slab::Heap, false, ISSUED>,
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

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Vacant<'a, T, Tag, MAX, M, N, ROOT>
{
    pub fn insert(self, value: T) -> key::Handle<Tag, MAX> {
        let key = key::Handle::new(self.entry.index().raw(), self.entry.generation());
        drop(self.entry.install(value));
        key
    }

    pub fn uninit(&mut self) -> &mut mem::MaybeUninit<T> {
        self.entry.uninit()
    }

    pub fn stage(self, value: T) -> slab::Occupied<'a, T, Tag, MAX, M, N, ROOT, true> {
        // SAFETY: the unpublished phase owns the installed value's sole destruction.
        slab::Occupied::new(unsafe { self.entry.install(value).phase() })
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool>
    Vacant<'a, T, Tag, MAX, entries::Interior<RECYCLE>>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn reserve(self) -> Vacant<'a, T, Tag, MAX, entries::Interior<RECYCLE>, 1, true, true> {
        // SAFETY: issuance transfers this exact reservation's generation retirement.
        Vacant::new(unsafe { self.entry.phase() })
    }

    pub fn occupy(self, value: T) -> slab::Occupied<'a, T, Tag, MAX, entries::Interior<RECYCLE>> {
        slab::Occupied::new(self.entry.install(value))
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize>
    Vacant<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn try_new(
        owner: &'a mut slab::Store<T, Tag, MAX, RECYCLE, N>,
    ) -> Result<Self, slab::Vacancy> {
        Ok(Self::new(
            owner.core.free().ok_or_else(|| owner.core.refusal())?,
        ))
    }

    pub fn at(owner: &'a mut slab::Store<T, Tag, MAX, RECYCLE, N>, index: u32) -> Option<Self> {
        Some(Self::new(owner.core.at(index)?))
    }

    pub fn in_range(
        owner: &'a mut slab::Store<T, Tag, MAX, RECYCLE, N>,
        range: ops::Range<u32>,
    ) -> Option<Self> {
        Some(Self::new(owner.core.in_range(range)?))
    }

    pub fn try_split(
        self,
        key: key::Handle<Tag, MAX>,
    ) -> Result<
        (
            Vacant<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, false>,
            slab::Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, false>,
        ),
        Rejected<
            key::Handle<Tag, MAX>,
            key::Observation<MAX, convert::Infallible, <cycle::Mode<RECYCLE> as Policy>::Retired>,
        >,
    > {
        let entry = entries::Occupied::try_key(self.entry.core, key)?;
        Ok((Vacant::new(self.entry), slab::Occupied::new(entry.take())))
    }
}

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Vacant<'a, T, Tag, MAX, M, N, ROOT, true>
{
    pub fn key(&self) -> key::Handle<Tag, MAX> {
        key::Handle::new(self.entry.index().raw(), self.entry.generation())
    }

    pub fn occupy(self, value: T) -> slab::Occupied<'a, T, Tag, MAX, M, N, ROOT> {
        // SAFETY: installation continues this issued reservation without releasing its identity.
        let pending = unsafe { self.entry.phase::<false, false>() };
        slab::Occupied::new(pending.install(value))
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

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize>
    Vacant<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, false>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// # Safety
    /// No lookup may borrow this reservation or publish its key before it is consumed.
    pub unsafe fn try_reserve(
        owner: &'a slab::Store<T, Tag, MAX, RECYCLE, N>,
    ) -> Result<Self, slab::Vacancy> {
        Ok(Self::new(
            owner.core.free().ok_or_else(|| owner.core.refusal())?,
        ))
    }
}
impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool>
    Vacant<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, 1, false>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// # Safety
    /// This unchanged owner has a free slot; no lookup may borrow or publish the reservation.
    pub unsafe fn claim(owner: &'a slab::Store<T, Tag, MAX, RECYCLE>) -> Self {
        let head = &owner.core.heads[0];
        let index = head.get();
        Self::new(unsafe { owner.core.head_at(head, index) })
    }
}
impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, const ROOT: bool>
    Vacant<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, ROOT>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// # Safety
    /// This reservation contains a complete T without loans or another destruction or pin obligation.
    pub unsafe fn publish(self) -> (key::Handle<Tag, MAX>, &'a mut T) {
        let index = self.entry.index();
        let entry = unsafe { self.entry.publish(index) };
        let key = key::Handle::new(index.raw(), entry.generation());
        (key, entry.into_mut())
    }
}

/// One initialized slot retaining its original pinned owner loan.
pub struct Anchored<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    const RECYCLE: bool = false,
    const N: usize = 1,
    S: slab::Storage = slab::Heap,
> where
    cycle::Mode<RECYCLE>: Policy,
{
    pub(in crate::depot) entry:
        entries::Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, true, false>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Anchored<'a, T, Tag, MAX, RECYCLE, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    /// # Safety
    /// This initialized slot retains its original exclusive pinned store loan.
    pub(in crate::depot) unsafe fn pinned(
        entry: entries::Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, true, false>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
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
        self.entry.discard();
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Anchored<'_, T, Tag, MAX, RECYCLE, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    /// # Safety
    /// This pinned value's destruction is complete and no value borrow remains.
    pub unsafe fn release(self) {
        drop(unsafe { self.entry.detach().phase::<false, true>() });
    }
}
