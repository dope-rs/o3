use std::mem;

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
    pub(in crate::depot) core: &'a entries::Core<T, MAX, M, N, S>,
    pub(in crate::depot) slot: &'a slab::Slot<T, MAX, M>,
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
    pub(in crate::depot) fn index(&self) -> links::Index {
        // SAFETY: this entry retains its exact slot in the original allocation.
        unsafe { self.slot.index(self.core.slots.as_ref()) }
    }

    pub(in crate::depot) fn generation(&self) -> key::Generation<MAX> {
        <M::Cycle as Policy>::generation(self.slot.metadata.generation.get())
    }

    /// # Safety
    /// The caller completes this exact slot's initialization or consuming transition.
    pub(in crate::depot::arena::slab) unsafe fn phase<
        const NEXT_LIVE: bool,
        const NEXT_ISSUED: bool,
    >(
        self,
    ) -> Entry<'a, T, MAX, M, N, S, NEXT_LIVE, NEXT_ISSUED> {
        let this = mem::ManuallyDrop::new(self);
        Entry {
            core: this.core,
            slot: this.slot,
        }
    }

    fn unlink_live(&mut self) {
        let plane = &self.core.slots;
        let pos = self.slot.metadata.position.get();
        let tail = self.core.live.get().wrapping_sub(1);
        if pos != tail {
            // SAFETY: the live entry owns one position of this initialized dense prefix.
            unsafe {
                let last = plane
                    .tail()
                    .get_unchecked(tail as usize)
                    .get()
                    .assume_init();
                plane
                    .tail()
                    .get_unchecked(pos as usize)
                    .set(mem::MaybeUninit::new(last));
                plane
                    .as_ref()
                    .get_unchecked(last as usize)
                    .metadata
                    .position
                    .set(pos);
            }
        }
        self.core.live.set(tail);
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const ISSUED: bool>
    Entry<'a, T, MAX, M, N, S, true, ISSUED>
{
    pub(in crate::depot) fn value(&self) -> &T {
        // SAFETY: this entry's live phase retains the initialized value.
        unsafe { self.slot.value() }
    }

    pub(in crate::depot) fn value_mut(&mut self) -> &mut T {
        // SAFETY: the live phase retains the original exclusive slot loan.
        unsafe { &mut *self.slot.value_ptr() }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, M, N, S, true, false>
{
    pub(in crate::depot::arena::slab) fn detach(
        self,
    ) -> entries::Entry<'a, T, MAX, M, N, S, false, false> {
        let mut this = mem::ManuallyDrop::new(self);
        this.unlink_live();
        Entry {
            core: this.core,
            slot: this.slot,
        }
    }

    pub(in crate::depot) fn remove(self) -> T {
        // SAFETY: the consuming live entry owns the value and immediately retires its slot.
        let value = unsafe { self.slot.take_value() };
        unsafe { self.release() };
        value
    }

    /// # Safety
    /// The value was consumed in place and has no outstanding loans.
    pub(in crate::depot::arena::slab) unsafe fn release(self) {
        drop(unsafe { self.detach().phase::<false, true>() });
    }

    pub(in crate::depot) fn discard(self) {
        // SAFETY: ownership of this initialized value passes to the terminal phase.
        drop(unsafe { self.phase::<true, true>() });
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, M, N, S, false, false>
{
    pub(in crate::depot) fn uninit(&mut self) -> &mut mem::MaybeUninit<T> {
        // SAFETY: this reservation owns the inactive value storage exclusively.
        unsafe { &mut *self.slot.value_ptr().cast::<mem::MaybeUninit<T>>() }
    }

    pub(in crate::depot) fn install(
        mut self,
        value: T,
    ) -> entries::Entry<'a, T, MAX, M, N, S, true, false> {
        self.uninit().write(value);
        let index = self.index();
        // SAFETY: this exact reserved value is initialized without outstanding loans.
        unsafe { self.publish(index) }
    }

    /// # Safety
    /// The exact reserved value is initialized and unborrowed.
    pub(in crate::depot::arena::slab) unsafe fn publish_key<Tag>(
        self,
    ) -> (
        key::Handle<Tag, MAX>,
        entries::Entry<'a, T, MAX, M, N, S, true, false>,
    ) {
        let index = self.index();
        let key = key::Handle::new(index.raw(), self.generation());
        (key, unsafe { self.publish(index) })
    }

    /// # Safety
    /// The exact value is initialized without loans, and index names this reservation.
    pub(in crate::depot::arena::slab) unsafe fn publish(
        self,
        index: links::Index,
    ) -> entries::Entry<'a, T, MAX, M, N, S, true, false> {
        let hold = mem::ManuallyDrop::new(self);
        let pos = hold.core.live.get();
        // SAFETY: this reservation proves the next dense position is below capacity.
        unsafe {
            hold.core
                .slots
                .tail()
                .get_unchecked(pos as usize)
                .set(mem::MaybeUninit::new(index.raw()));
        }
        hold.core.live.set(pos + 1);
        hold.slot.metadata.position.set(pos);
        hold.slot.metadata.state.set(M::TAKEN);
        Entry {
            core: hold.core,
            slot: hold.slot,
        }
    }
}

impl<'a, T, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, true, false>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    pub(in crate::depot) fn into_mut(self) -> &'a mut T {
        // SAFETY: this exclusive initialized loan transfers to the returned value.
        // Exclusive Drop does not access the slot.
        unsafe { &mut *self.slot.value_ptr() }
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
                self.slot.metadata.state.set(slab::State::Occupied);
            }
            return;
        }
        if ISSUED {
            if LIVE {
                // SAFETY: this terminal phase owns the initialized value's sole destruction.
                unsafe { self.slot.drop_value() };
                self.unlink_live();
            }
            match <M::Cycle as Policy>::next::<MAX>(self.slot.metadata.generation.get()) {
                Ok(epoch) => self.slot.metadata.generation.set(epoch),
                Err(retired) => {
                    self.slot.metadata.state.set(slab::State::Retired(retired));
                    if let Some(count) = self.core.slots.retired() {
                        count.set(count.get().wrapping_add(1));
                    }
                    return;
                }
            }
        }

        let index = self.index().raw();
        let head = self.core.partition(index).replace(index);
        // SAFETY: the entry owns this non-value slot and the original free partition.
        unsafe {
            self.slot.set_links(crate::depot::raw::SlabLinks {
                next: head,
                prev: entries::NONE,
            })
        };
        self.slot.metadata.state.set(slab::State::Free);
        if head != entries::NONE {
            // SAFETY: the previous head remains free in this exact owner.
            unsafe {
                self.core
                    .slots
                    .as_ref()
                    .get_unchecked(head as usize)
                    .set_prev(index)
            };
        }
    }
}

impl<'a, T, const MAX: u32, const N: usize, S: slab::Storage>
    Entry<'a, T, MAX, entries::Exclusive, N, S, true, false>
{
    pub(in crate::depot) fn replace(&mut self, next: key::Generation<MAX>, value: T) -> T {
        let prior = mem::replace(self.value_mut(), value);
        self.slot.metadata.generation.set(next);
        prior
    }
}
