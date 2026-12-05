use std::{
    mem::{self, ManuallyDrop},
    ops::Deref,
    ptr,
};

use crate::depot;
use crate::depot::{
    arena::slab::{
        self, Plane, entries,
        key::{self, cycle, cycle::Policy},
    },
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
        core: &'a entries::Core<T, MAX, M, N, S>,
        index: links::Index,
    ) -> Self {
        Self {
            position: unsafe { slab::raw::Position::new(core, index) },
        }
    }

    fn into_place(self) -> slab::raw::Position<'a, T, MAX, M, N, S, LIVE> {
        let held = ManuallyDrop::new(self);
        // SAFETY: the consuming operation transfers this one position and disarms the old Drop.
        unsafe { ptr::read(&held.position) }
    }

    fn phase<const NEXT_LIVE: bool, const NEXT_ISSUED: bool>(
        self,
    ) -> Entry<'a, T, MAX, M, N, S, NEXT_LIVE, NEXT_ISSUED> {
        let prior = self.into_place();
        // SAFETY: the owning transition established the destination phase before transfer.
        unsafe { Entry::new(prior.core(), prior.index()) }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const ISSUED: bool>
    Entry<'a, T, MAX, M, N, S, true, ISSUED>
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
        let slot = self.slot();
        // SAFETY: this live entry solely owns removal of this exact dense member.
        unsafe { self.position.unlink(slot) };
        slot.metadata.state.set(slab::State::Reserved);
        self.phase()
    }

    pub(in crate::depot) fn remove(self) -> T {
        // SAFETY: this live loan owns the value; detach transfers only physical retirement.
        let value = unsafe { self.slot().take_value() };
        // SAFETY: the value was transferred and no payload borrow survives.
        unsafe { self.release() };
        value
    }

    /// # Safety
    /// Destruction or transfer is complete and no value or pin loan remains.
    pub(in crate::depot::arena::slab) unsafe fn release(self) {
        // SAFETY: the payload has ended and this exact member is still linked.
        unsafe { self.position.unlink(self.slot()) };
        self.phase::<false, true>();
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, M, N, S, true, true>
{
    pub(in crate::depot::arena::slab) fn commit(self) -> Entry<'a, T, MAX, M, N, S, true, false> {
        Entry {
            position: self.into_place(),
        }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const LIVE: bool>
    Entry<'a, T, MAX, M, N, S, LIVE, false>
{
    pub(in crate::depot) fn issue(self) -> Entry<'a, T, MAX, M, N, S, LIVE, true> {
        Entry {
            position: self.into_place(),
        }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, M, N, S, false, false>
{
    /// # Safety
    /// This exact reserved value is initialized and unborrowed.
    pub(in crate::depot::arena::slab) unsafe fn publish_key<Tag>(
        self,
    ) -> (
        key::Handle<Tag, MAX>,
        Entry<'a, T, MAX, M, N, S, true, false>,
    ) {
        let key = key::Handle::new(self.index().raw(), self.generation());
        (key, unsafe { self.publish() })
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
        // SAFETY: this reservation now contains the initialized value without outstanding loans.
        unsafe { self.publish() }
    }

    /// # Safety
    /// The reserved value is complete and unborrowed.
    pub(in crate::depot::arena::slab) unsafe fn publish<const STAGED: bool>(
        self,
    ) -> Entry<'a, T, MAX, M, N, S, true, STAGED> {
        let pos = self.core().live.get();
        let slot = self.slot();
        // SAFETY: the retained reservation leaves room at the end of the live prefix.
        unsafe {
            self.core()
                .slots
                .tail()
                .get_unchecked(pos as usize)
                .set(mem::MaybeUninit::new(self.index().raw()))
        };
        self.core().live.set(pos + 1);
        slot.metadata.position.set(pos);
        slot.metadata.state.set(M::TAKEN);
        self.phase()
    }
}

impl<'a, T, const MAX: u32, const RECYCLE: bool, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, true, false>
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
        if !ISSUED && LIVE {
            if M::REENTRANT {
                self.slot().metadata.state.set(slab::State::Occupied);
            }
            return;
        }
        let slot = self.slot();
        if ISSUED {
            if LIVE {
                // SAFETY: this terminal phase owns the initialized value's sole destruction.
                unsafe { slot.drop_value() };
                // SAFETY: the original member stayed live until its destructor returned.
                unsafe { self.position.unlink(slot) };
            }
            match <M::Cycle as Policy>::next::<MAX>(slot.metadata.generation.get()) {
                Ok(epoch) => slot.metadata.generation.set(epoch),
                Err(retired) => {
                    slot.metadata.state.set(slab::State::Retired(retired));
                    if let Some(count) = self.core().slots.retired() {
                        count.set(count.get().wrapping_add(1));
                    }
                    return;
                }
            }
        }
        let index = self.index().raw();
        let head = self.core().partition(index).replace(index);
        // SAFETY: the entry owns this non-value slot and the former head belongs to this free chain.
        unsafe {
            slot.set_links(depot::raw::SlabLinks {
                next: head,
                prev: entries::NONE,
            });
            slot.metadata.state.set(slab::State::Free);
            if head != entries::NONE {
                self.core()
                    .slots
                    .as_ref()
                    .get_unchecked(head as usize)
                    .set_prev(index);
            }
        }
    }
}

impl<'a, T, const MAX: u32, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, entries::Exclusive, N, S, true, false>
{
    pub(in crate::depot) fn replace(&mut self, next: key::Generation<MAX>, value: T) -> T {
        let prior = mem::replace(self.value_mut(), value);
        self.slot().metadata.generation.set(next);
        prior
    }
}
