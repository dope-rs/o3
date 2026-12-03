use crate::mem::Rejected;
use std::{convert, marker, mem, ops, pin::Pin};

use crate::depot::{
    arena::slab::{
        self, entries,
        key::{self, cycle, cycle::Policy},
        lookup,
    },
    capacity::Physical,
    index::Initialized,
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

    pub fn stage(self, value: T) -> Occupied<'a, T, Tag, MAX, M, N, ROOT, true> {
        // SAFETY: the unpublished phase owns the installed value's sole destruction.
        Occupied::new(unsafe { self.entry.install(value).phase() })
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

    pub fn occupy(self, value: T) -> Occupied<'a, T, Tag, MAX, entries::Interior<RECYCLE>> {
        Occupied::new(self.entry.install(value))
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
            Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, false>,
        ),
        Rejected<
            key::Handle<Tag, MAX>,
            key::Observation<MAX, convert::Infallible, <cycle::Mode<RECYCLE> as Policy>::Retired>,
        >,
    > {
        let entry = entries::Occupied::try_key(self.entry.core, key)?;
        Ok((Vacant::new(self.entry), Occupied::new(entry.take())))
    }
}

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Vacant<'a, T, Tag, MAX, M, N, ROOT, true>
{
    pub fn key(&self) -> key::Handle<Tag, MAX> {
        key::Handle::new(self.entry.index().raw(), self.entry.generation())
    }

    pub fn occupy(self, value: T) -> Occupied<'a, T, Tag, MAX, M, N, ROOT> {
        // SAFETY: installation continues this issued reservation without releasing its identity.
        let pending = unsafe { self.entry.phase::<false, false>() };
        Occupied::new(pending.install(value))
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

/// One initialized slot retaining its exclusive value loan.
pub struct Occupied<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    M: entries::Mode = entries::Exclusive,
    const N: usize = 1,
    const ROOT: bool = true,
    const OWNED: bool = false,
> {
    pub(in crate::depot) entry: entries::Entry<'a, T, MAX, M, N, slab::Heap, true, OWNED>,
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
    const OWNED: bool,
> Occupied<'a, T, Tag, MAX, M, N, ROOT, OWNED>
{
    pub(in crate::depot::arena::slab) fn new(
        entry: entries::Entry<'a, T, MAX, M, N, slab::Heap, true, OWNED>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn key(&self) -> key::Handle<Tag, MAX> {
        key::Handle::new(self.entry.index().raw(), self.entry.generation())
    }

    pub fn get(&self) -> &T {
        self.entry.value()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.entry.value_mut()
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, const ROOT: bool>
    Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, ROOT>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn into_mut(self) -> &'a mut T {
        self.entry.into_mut()
    }

    /// # Safety
    /// T's ownership and destruction obligations have transferred or completed.
    /// No value loan or pinning obligation remains.
    pub unsafe fn release(self) {
        // SAFETY: the consumed value leaves only this issued identity to retire.
        drop(unsafe { self.entry.detach().phase::<false, true>() });
    }

    pub fn take(
        self,
    ) -> (
        Vacant<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, ROOT, true>,
        T,
    ) {
        // SAFETY: this exclusive live loan owns the value's sole take authority.
        let value = unsafe { self.entry.slot.take_value() };
        let pending = self.entry.detach();
        pending.slot.metadata.state.set(slab::State::Reserved);
        // SAFETY: this withdrawn identity stays issued until restoration or retirement.
        (Vacant::new(unsafe { pending.phase() }), value)
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize>
    Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn try_new(
        owner: &'a mut slab::Store<T, Tag, MAX, RECYCLE, N>,
        key: key::Handle<Tag, MAX>,
    ) -> Result<
        Self,
        Rejected<
            key::Handle<Tag, MAX>,
            key::Observation<MAX, convert::Infallible, <cycle::Mode<RECYCLE> as Policy>::Retired>,
        >,
    > {
        Ok(Self::new(
            entries::Occupied::try_key(&owner.core, key)?.take(),
        ))
    }

    pub fn at(owner: &'a mut slab::Store<T, Tag, MAX, RECYCLE, N>, index: u32) -> Option<Self> {
        Some(Self::new(entries::Occupied::at(&owner.core, index)?.take()))
    }

    pub fn try_at(
        owner: &'a mut slab::Store<T, Tag, MAX, RECYCLE, N>,
        index: u32,
    ) -> Result<
        Self,
        lookup::Error<
            <entries::Exclusive<RECYCLE> as entries::Mode>::Busy,
            <<entries::Exclusive<RECYCLE> as entries::Mode>::Cycle as Policy>::Retired,
        >,
    > {
        Ok(Self::new(
            entries::Occupied::try_at(&owner.core, index)?.take(),
        ))
    }

    pub fn from_live<P>(
        live: crate::depot::raw::Proof<
            (&'a mut slab::Store<T, Tag, MAX, RECYCLE, N>, links::Index),
            Initialized<P>,
        >,
    ) -> Self {
        let (owner, index) = live.into_inner();
        // SAFETY: the original proof retains this exclusive initialized slot.
        Self::new(unsafe { owner.core.project(index) })
    }

    pub fn project<P>(live: crate::depot::raw::Proof<(&Self, links::Index), Initialized<P>>) -> &T {
        let (owner, index) = live.into_inner();
        // SAFETY: this initialized neighbor stays in the same exclusive root loan.
        unsafe { owner.entry.core.read(index) }
    }
}

impl<'a, T, Tag, const MAX: u32>
    TryFrom<
        crate::depot::raw::Proof<
            (&'a mut slab::Store<T, Tag, MAX>, key::Handle<Tag, MAX>),
            Physical,
        >,
    > for Occupied<'a, T, Tag, MAX>
{
    type Error = (
        key::Handle<Tag, MAX>,
        key::Observation<MAX, convert::Infallible, (), convert::Infallible>,
    );

    fn try_from(
        proof: crate::depot::raw::Proof<
            (&'a mut slab::Store<T, Tag, MAX>, key::Handle<Tag, MAX>),
            Physical,
        >,
    ) -> Result<Self, Self::Error> {
        let (owner, key) = proof.into_inner();
        // SAFETY: the original physical proof bounds this key in the same owner.
        Ok(Self::new(
            unsafe { entries::Occupied::try_bound(&owner.core, key) }?.take(),
        ))
    }
}

impl<T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Occupied<'_, T, Tag, MAX, M, N, ROOT>
{
    pub fn remove(self) -> T {
        self.entry.remove()
    }

    pub fn discard(self) {
        self.entry.discard();
    }
}

impl<T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Occupied<'_, T, Tag, MAX, M, N, ROOT, true>
{
    pub fn publish(self) {
        // SAFETY: publication returns this initialized value to its original owner.
        drop(unsafe { self.entry.phase::<true, false>() });
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, const ROOT: bool>
    Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, ROOT, true>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn commit(self) -> Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE>, N, ROOT> {
        // SAFETY: publication transfers this initialized slot into its live loan.
        Occupied::new(unsafe { self.entry.phase() })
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

/// One reserved slot of a pinned store awaiting its first value.
pub struct Anchor<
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
        entries::Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, false, false>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Anchor<'a, T, Tag, MAX, RECYCLE, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    /// # Safety
    /// The original exclusive store loan remains pinned for this lifetime.
    pub(in crate::depot) unsafe fn pinned(
        entry: entries::Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, false, false>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn index(&self) -> u32 {
        self.entry.index().raw()
    }

    pub fn insert(self, value: T) -> key::Handle<Tag, MAX> {
        self.occupy(value).0
    }

    pub fn uninit(&mut self) -> &mut mem::MaybeUninit<T> {
        self.entry.uninit()
    }

    pub fn occupy(
        mut self,
        value: T,
    ) -> (
        key::Handle<Tag, MAX>,
        Anchored<'a, T, Tag, MAX, RECYCLE, N, S>,
    ) {
        self.uninit().write(value);
        // SAFETY: this exact reserved value is initialized without outstanding loans.
        unsafe { self.publish() }
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Anchor<'a, T, Tag, MAX, RECYCLE, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    /// # Safety
    /// This exact reservation is initialized, unborrowed, and was not previously pinned.
    pub unsafe fn publish(
        self,
    ) -> (
        key::Handle<Tag, MAX>,
        Anchored<'a, T, Tag, MAX, RECYCLE, N, S>,
    ) {
        let index = self.entry.index();
        let key = key::Handle::new(index.raw(), self.entry.generation());
        // SAFETY: the initialized reservation retains its original pinned owner.
        let entry = unsafe { self.entry.publish(index) };
        (key, unsafe { Anchored::pinned(entry) })
    }
}
