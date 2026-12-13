use std::{marker, mem, ops::Deref};

use crate::depot::{
    arena::slab::{
        self, Plane, Written, entries,
        key::{self, cycle, cycle::Policy},
    },
    capacity,
    queue::links,
};

pub(in crate::depot) struct Entry<
    'a,
    T,
    const MAX: u32,
    M: entries::Mode,
    const N: usize,
    S: slab::Storage,
    const LIVE: bool,
    const ISSUED: bool,
> {
    pub(super) position: slab::raw::Position<'a, T, MAX, M, N, S, LIVE>,
}

impl<
    'a,
    T,
    const MAX: u32,
    M: entries::Mode,
    const N: usize,
    S: slab::Storage,
    const LIVE: bool,
    const ISSUED: bool,
> Deref for Entry<'a, T, MAX, M, N, S, LIVE, ISSUED>
{
    type Target = slab::raw::Position<'a, T, MAX, M, N, S, LIVE>;

    fn deref(&self) -> &Self::Target {
        &self.position
    }
}

impl<
    'a,
    T,
    const MAX: u32,
    M: entries::Mode,
    const N: usize,
    S: slab::Storage,
    const LIVE: bool,
    const ISSUED: bool,
> Entry<'a, T, MAX, M, N, S, LIVE, ISSUED>
{
    /// # Safety
    /// This position belongs to the original core and is exclusively held in the specified phase.
    pub(in crate::depot::arena::slab) unsafe fn new(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        index: links::Index,
    ) -> Self {
        Self {
            position: unsafe { slab::raw::Position::new(core, index) },
        }
    }

    fn phase<const NEXT_LIVE: bool, const NEXT_ISSUED: bool>(
        self,
    ) -> Entry<'a, T, MAX, M, N, S, NEXT_LIVE, NEXT_ISSUED> {
        let prior = slab::raw::Position::recover(self);
        // SAFETY: the owning transition established the destination phase before transfer.
        unsafe { Entry::new(prior.core(), prior.index()) }
    }
}

impl<T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const ISSUED: bool>
    Entry<'_, T, MAX, M, N, S, true, ISSUED>
{
    pub(in crate::depot) fn value(&self) -> &T {
        // SAFETY: the live phase retains the initialized value.
        unsafe { self.slot().value() }
    }

    pub(in crate::depot) fn value_mut(&mut self) -> &mut T {
        // SAFETY: the live phase retains the original exclusive slot loan.
        unsafe { &mut *self.slot().value_ptr() }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, M, N, S, true, false>
{
    pub(in crate::depot::arena::slab) fn withdraw(self) -> Entry<'a, T, MAX, M, N, S, false, true> {
        let member = slab::raw::Retirement::new(&self.position);
        // SAFETY: this live entry solely owns removal of this exact dense member.
        unsafe { member.unlink() };
        member.slot.metadata.state.set(slab::State::Reserved);
        self.phase()
    }

    pub(in crate::depot) fn remove(self) -> T {
        let member = slab::raw::Retirement::new(&slab::raw::Position::recover(self));
        // SAFETY: the consumed live entry owns the unpinned value and its retirement.
        unsafe { member.take() }
    }

    /// # Safety
    /// Destruction or transfer is complete and no value or pin loan remains.
    pub(in crate::depot::arena::slab) unsafe fn release(self) {
        unsafe {
            slab::raw::Retirement::new(&slab::raw::Position::recover(self)).recycle::<true>()
        };
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, M, N, S, true, true>
{
    pub(in crate::depot::arena::slab) fn commit(self) -> Entry<'a, T, MAX, M, N, S, true, false> {
        Entry {
            position: slab::raw::Position::recover(self),
        }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const LIVE: bool>
    Entry<'a, T, MAX, M, N, S, LIVE, false>
{
    pub(in crate::depot) fn issue(self) -> Entry<'a, T, MAX, M, N, S, LIVE, true> {
        Entry {
            position: slab::raw::Position::recover(self),
        }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, const OWNED: bool>
    Entry<'a, T, MAX, M, N, slab::Heap, true, OWNED>
{
    pub(in crate::depot::arena::slab) fn occupied<Tag, const ROOT: bool>(
        self,
        tag: marker::PhantomData<fn() -> Tag>,
    ) -> slab::raw::Occupied<'a, T, Tag, MAX, M, N, ROOT, OWNED> {
        slab::raw::Occupied { entry: self, tag }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Written<Entry<'a, T, MAX, M, N, S, false, false>>
{
    pub(in crate::depot::arena::slab) fn publish_key<Tag>(
        self,
    ) -> (
        key::Handle<Tag, MAX>,
        Entry<'a, T, MAX, M, N, S, true, false>,
    ) {
        let key = key::Handle::new(self.0.index().raw(), self.0.generation());
        (key, self.publish())
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const ISSUED: bool>
    Entry<'a, T, MAX, M, N, S, false, ISSUED>
{
    pub(in crate::depot) fn uninit(&mut self) -> &mut mem::MaybeUninit<T> {
        // SAFETY: this reservation owns the storage; the caller retains any transferred destruction.
        unsafe { &mut *self.slot().value_ptr().cast::<mem::MaybeUninit<T>>() }
    }

    pub(in crate::depot) fn install<const STAGED: bool>(
        mut self,
        value: T,
    ) -> Entry<'a, T, MAX, M, N, S, true, STAGED> {
        self.uninit().write(value);
        Written(self).publish()
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const ISSUED: bool>
    Written<Entry<'a, T, MAX, M, N, S, false, ISSUED>>
{
    pub(in crate::depot::arena::slab) fn publish<const STAGED: bool>(
        self,
    ) -> Entry<'a, T, MAX, M, N, S, true, STAGED> {
        let entry = self.0;
        let pos = entry.core().live.get().raw();
        let slot = entry.slot();
        // SAFETY: the retained reservation leaves room at the end of the live prefix.
        unsafe {
            entry
                .core()
                .slots
                .tail()
                .get_unchecked(pos as usize)
                .set(mem::MaybeUninit::new(entry.index().raw()))
        };
        entry.core().live.set(capacity::Count::new(pos + 1));
        slot.metadata.position.set(pos);
        slot.metadata.state.set(M::TAKEN);
        entry.phase()
    }
}

impl<'a, T, const MAX: u32, const RECYCLE: bool, L: Copy + Eq, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, entries::Exclusive<RECYCLE, L>, N, S, true, false>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub(in crate::depot) fn into_mut(self) -> &'a mut T {
        // SAFETY: this exclusive live loan transfers to T; its Drop needs no physical access.
        unsafe { &mut *self.slot().value_ptr() }
    }
}

impl<
    T,
    const MAX: u32,
    M: entries::Mode,
    const N: usize,
    S: slab::Storage,
    const LIVE: bool,
    const ISSUED: bool,
> Drop for Entry<'_, T, MAX, M, N, S, LIVE, ISSUED>
{
    fn drop(&mut self) {
        if ISSUED || !LIVE {
            // SAFETY: this terminal phase owns the slot and any initialized value.
            unsafe { slab::raw::Retirement::new(&self.position).finish::<ISSUED>() };
        } else if M::REENTRANT {
            self.slot().metadata.state.set(slab::State::Occupied);
        }
    }
}

impl<T, const MAX: u32, const N: usize, S: slab::Storage>
    Entry<'_, T, MAX, entries::Exclusive, N, S, true, false>
{
    pub(in crate::depot) fn replace(&mut self, next: key::Generation<MAX>, value: T) -> T {
        let prior = mem::replace(self.value_mut(), value);
        self.slot().metadata.generation.set(next);
        prior
    }
}
