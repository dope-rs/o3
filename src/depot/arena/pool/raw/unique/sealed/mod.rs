use std::{array, marker, mem, ops, pin, ptr};

use crate::depot::arena::pool::{
    self, recycle,
    shared::{Initialized, Resident},
};

mod policy;

pub(in crate::depot::arena::pool::raw) use policy::Policy;

#[repr(transparent)]
pub struct Unique<'a, T, P: Policy<T> = ()> {
    pub(in crate::depot::arena::pool::raw) entry: ptr::NonNull<pool::raw::Entry<T>>,
    owner: pool::Domain<'a, T, P>,
}

impl<T, P: Policy<T>> Unique<'_, T, P> {
    pub(in crate::depot::arena::pool::raw) unsafe fn from_entry(
        entry: ptr::NonNull<pool::raw::Entry<T>>,
    ) -> Self {
        Self {
            entry,
            owner: marker::PhantomData,
        }
    }

    pub fn get(&self) -> pin::Pin<&T> {
        // SAFETY: the owned entry is structurally pinned for the retained borrow.
        unsafe { pin::Pin::new_unchecked(&self.entry.as_ref().value) }
    }
}

impl<'a, T> Unique<'a, T> {
    pub fn get_mut(&mut self) -> pin::Pin<&mut T> {
        // SAFETY: the owned entry is structurally pinned for the retained mutable borrow.
        unsafe { pin::Pin::new_unchecked(&mut self.entry.as_mut().value) }
    }

    /// # Safety
    /// This pool has at least one recycled or unissued entry at this call.
    pub unsafe fn take(owner: &'a recycle::Header<T>) -> Self {
        let slot = match pool::raw::Vacant::recycled(owner) {
            Some(slot) => slot,
            // SAFETY: the reserved entry is unissued when the free list is empty.
            None => unsafe { pool::raw::Vacant::unissued(owner, owner.unissued_end.get()) },
        };
        slot.reserve()
    }

    /// # Safety
    /// Keep the original store live through every use and drop of the reservation.
    pub unsafe fn detach(self) -> pool::raw::Detached<T> {
        pool::raw::Detached(mem::ManuallyDrop::new(self).entry)
    }
}

impl<'a, T> Unique<'a, Resident<T>, Initialized> {
    fn publish<const N: usize>(self) -> [pool::raw::Shared<'a, T>; N] {
        const { assert!(N == 1 || N == 2) };
        if N == 1 {
            // SAFETY: begin/into_unique retain an initialized value with an empty reference domain.
            unsafe { crate::mem::raw::Edge::activate(self.get().get_ref()) };
        } else {
            // SAFETY: this unique view owns the empty domain and publishes exactly two edges.
            unsafe { crate::mem::raw::Edge::start_pair(self.get().get_ref()) };
        }
        let this = mem::ManuallyDrop::new(self);
        array::from_fn(|_edge| pool::raw::Shared {
            entry: unsafe { crate::mem::raw::Owner::from_raw(this.entry.cast()) },
        })
    }

    pub fn freeze(self) -> pool::raw::Shared<'a, T> {
        let [owner] = self.publish();
        owner
    }

    pub fn freeze_pair(self) -> (pool::raw::Shared<'a, T>, pool::raw::Shared<'a, T>) {
        let [first, second] = self.publish();
        (first, second)
    }
}

impl<T, P: Policy<T>> Drop for Unique<'_, T, P> {
    fn drop(&mut self) {
        P::retire(pool::raw::Terminal {
            entry: self.entry,
            owner: marker::PhantomData,
        });
    }
}

impl<'owner, T> Unique<'owner, Resident<T>> {
    pub fn begin(mut self, value: T) -> Unique<'owner, Resident<T>, Initialized> {
        // SAFETY: this unique reservation owns the vacant value field until publication.
        unsafe { self.entry.as_mut() }.value.value.write(value);
        unsafe { Unique::from_entry(mem::ManuallyDrop::new(self).entry) }
    }

    pub fn commit(self, value: T) -> pool::raw::Shared<'owner, T> {
        self.begin(value).freeze()
    }
}

impl<T> ops::Deref for Unique<'_, Resident<T>, Initialized> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        unsafe { self.get().get_ref().value.assume_init_ref() }
    }
}

impl<T> ops::DerefMut for Unique<'_, Resident<T>, Initialized> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { self.entry.as_mut().value.value.assume_init_mut() }
    }
}
