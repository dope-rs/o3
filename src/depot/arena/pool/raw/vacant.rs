use std::{mem, ptr};

use crate::depot::arena::pool::{self, recycle};

pub struct Vacant<'a, T> {
    entry: ptr::NonNull<pool::raw::Entry<T>>,
    owner: &'a recycle::Header<T>,
}

impl<'a, T> Vacant<'a, T> {
    pub(crate) fn new(owner: &'a recycle::Header<T>) -> Option<Self> {
        if let Some(slot) = Self::recycled(owner) {
            return Some(slot);
        }
        let end = owner.unissued_end.get();
        // SAFETY: a distinct end bounds a nonempty prefix of this allocation.
        (end != owner.first).then(|| unsafe { Self::unissued(owner, end) })
    }

    pub(in crate::depot::arena::pool::raw) fn recycled(
        owner: &'a recycle::Header<T>,
    ) -> Option<Self> {
        let entry = ptr::NonNull::new(owner.free.get())?;
        // SAFETY: recycle stores the old free head in this entry before it can be taken.
        owner
            .free
            .set(unsafe { entry.as_ref().state.get().assume_init() }.cast());
        Some(Self { entry, owner })
    }

    pub(in crate::depot::arena::pool::raw) unsafe fn unissued(
        owner: &'a recycle::Header<T>,
        end: *mut pool::raw::Entry<T>,
    ) -> Self {
        // SAFETY: end bounds the nonempty unissued prefix of this live pool.
        let entry = unsafe { ptr::NonNull::new_unchecked(end.sub(1)) };
        owner.unissued_end.set(entry.as_ptr());
        Self { entry, owner }
    }

    pub fn reserve(self) -> pool::raw::Unique<'a, T> {
        let owner = ptr::from_ref(self.owner).cast_mut();
        unsafe { self.reserve_at(owner) }
    }

    pub(in crate::depot::arena::pool::raw) unsafe fn reserve_at(
        self,
        owner: *mut recycle::Header<T>,
    ) -> pool::raw::Unique<'a, T> {
        let this = mem::ManuallyDrop::new(self);
        unsafe { this.entry.as_ref() }
            .state
            .set(mem::MaybeUninit::new(owner));
        unsafe { pool::raw::Unique::from_entry(this.entry) }
    }

    pub(in crate::depot::arena::pool::raw) fn recycle(slot: pool::raw::Terminal<'a, T>) {
        let owner = unsafe { &*slot.entry.as_ref().state.get().assume_init() };
        drop(Self {
            entry: slot.entry,
            owner,
        });
    }
}

impl<T> Drop for Vacant<'_, T> {
    fn drop(&mut self) {
        let next = self.owner.free.replace(self.entry.as_ptr());
        unsafe { self.entry.as_ref() }
            .state
            .set(mem::MaybeUninit::new(next.cast()));
    }
}
