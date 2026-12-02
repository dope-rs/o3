use crate::base::num;
use crate::depot::{
    arena::slab::{self, entries, external},
    index::Initialized,
    queue::links,
};
use std::{marker, mem::MaybeUninit, pin::Pin, ptr};
pub struct Anchor<'a, T, G: num::Step, Tag = ()> {
    pub(in crate::depot::arena::slab) entry: entries::Entry<
        'a,
        external::Stamped<T, G>,
        1,
        entries::Exclusive<true>,
        1,
        slab::Lazy,
        false,
        false,
    >,
    pub(in crate::depot::arena::slab) next: &'a mut Option<G>,
    pub(in crate::depot::arena::slab) generation: G,
    pub(in crate::depot::arena::slab) tag: marker::PhantomData<fn() -> Tag>,
}

pub struct Anchored<'a, T, G: num::Step, Tag = ()> {
    pub(in crate::depot) entry: entries::Entry<
        'a,
        external::Stamped<T, G>,
        1,
        entries::Exclusive<true>,
        1,
        slab::Lazy,
        true,
        false,
    >,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag> Anchor<'a, T, G, Tag> {
    pub fn index(&self) -> u32 {
        self.entry.index().raw()
    }

    pub fn uninit(&mut self) -> &mut MaybeUninit<T> {
        let stamp = self.entry.uninit().as_mut_ptr();
        // SAFETY: this exact reservation owns the inactive stamped payload.
        unsafe { &mut *ptr::addr_of_mut!((*stamp).value).cast::<MaybeUninit<T>>() }
    }

    pub fn occupy(mut self, value: T) -> (external::Key<G, Tag>, Anchored<'a, T, G, Tag>) {
        self.uninit().write(value);
        // SAFETY: this exact reserved value is initialized without outstanding loans.
        unsafe { self.publish() }
    }

    /// # Safety
    /// This reserved value is initialized, unborrowed, and was not previously pinned.
    pub unsafe fn publish(mut self) -> (external::Key<G, Tag>, Anchored<'a, T, G, Tag>) {
        let epoch = self.generation;
        let stamp = self.entry.uninit().as_mut_ptr();
        unsafe { ptr::addr_of_mut!((*stamp).generation).write(epoch) };
        let index = self.entry.index();
        let entry = unsafe { self.entry.publish(index) };
        *self.next = epoch.next();
        (external::Key::new(index.raw(), epoch), unsafe {
            Anchored::pinned(entry)
        })
    }
}

impl<'a, T, G: num::Step, Tag> Anchored<'a, T, G, Tag> {
    /// # Safety
    /// This exact initialized stamped slot retains its exclusive pinned store loan.
    pub(in crate::depot) unsafe fn pinned(
        entry: entries::Entry<
            'a,
            external::Stamped<T, G>,
            1,
            entries::Exclusive<true>,
            1,
            slab::Lazy,
            true,
            false,
        >,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn value(&mut self) -> Pin<&mut T> {
        // SAFETY: this initialized stamp stays pinned under the original owner loan.
        unsafe { Pin::new_unchecked(self.entry.value_mut()) }.pinned()
    }

    pub fn into_value(self) -> Pin<&'a mut T> {
        // SAFETY: the original exclusive pinned owner loan outlives this projection.
        unsafe { Pin::new_unchecked(self.entry.into_mut()) }.pinned()
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        // SAFETY: the original pinned guard owns this stamped payload storage.
        unsafe { ptr::addr_of_mut!((*self.entry.slot.value_ptr()).value) }
    }

    pub fn project<P>(live: crate::depot::raw::Proof<(&Self, links::Index), Initialized<P>>) -> &T {
        let (owner, index) = live.into_inner();
        // SAFETY: this initialized neighbor stays in the original pinned owner loan.
        &unsafe { owner.entry.core.read(index) }.value
    }

    pub fn discard(self) {
        self.entry.discard();
    }
}

impl<T, G: num::Step, Tag> Anchored<'_, T, G, Tag> {
    /// # Safety
    /// T's destruction is complete and no value borrow or pin obligation remains.
    pub unsafe fn release(self) {
        drop(unsafe { self.entry.detach().phase::<false, true>() });
    }
}
