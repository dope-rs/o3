use std::{mem, ptr, slice};

use crate::depot::queue::ring;

/// Exclusive access to the state and disjoint backing of one ring.
/// # Safety
/// Projection returns normally with this owner's exact state and complete backing.
pub unsafe trait RingEdit {
    type Item;

    /// # Safety
    /// The original exclusive owner loan retains an initialized front for this borrow.
    unsafe fn first(&self) -> &Self::Item;

    /// Lends the two initialized runs under one exclusive owner loan.
    /// # Safety
    /// Preserve owner invariants after mutation, unless terminal ownership prevents reuse.
    unsafe fn slices_mut(&mut self) -> (&mut [Self::Item], &mut [Self::Item]) {
        // SAFETY: RingEdit retains the exact initialized logical range;
        // the physical runs are disjoint under the complete exclusive owner loan.
        unsafe {
            let (state, entries) = self.parts_mut();
            let (start, [front, back]) = state.prefix(entries.len(), state.len());
            let entries = entries.as_mut_ptr().cast::<Self::Item>();
            (
                slice::from_raw_parts_mut(entries.add(start), front),
                slice::from_raw_parts_mut(entries, back),
            )
        }
    }

    /// # Safety
    /// Preserve state, initialization, and ownership invariants unless terminal ownership prevents reuse.
    unsafe fn parts_mut(&mut self) -> (&mut ring::State<u32>, &mut [mem::MaybeUninit<Self::Item>]);

    /// # Safety
    /// The caller retains an exclusive nonempty owner and must preserve its metadata.
    /// Implementations must retain this exact owner and its initialized front.
    unsafe fn front_raw(&mut self) -> ring::Front<'_, Self> {
        unsafe { ring::Front::new(self) }
    }

    /// # Safety
    /// The exclusive owner has spare capacity; the caller must preserve its metadata.
    /// Implementations must retain this exact owner and its vacancy.
    unsafe fn vacant_raw(&mut self) -> ring::Vacant<'_, Self> {
        unsafe { ring::Vacant::new(self) }
    }

    /// # Safety
    /// Consume both initialized runs once without outstanding loans or reentry.
    /// Clear their state before reuse, or finish destruction without revisiting them.
    unsafe fn drop_values(&mut self) {
        if mem::needs_drop::<Self::Item>() {
            // SAFETY: this exclusive owner retains both disjoint initialized runs.
            let (front, back) = unsafe { self.slices_mut() };
            unsafe {
                ptr::drop_in_place(front);
                ptr::drop_in_place(back);
            }
        }
    }
}

// SAFETY: the FIFO's exclusive loan retains its disjoint state and backing.
unsafe impl<T> RingEdit for ring::Fifo<T> {
    type Item = T;

    unsafe fn first(&self) -> &T {
        unsafe { &*self.block.as_ptr().add(self.state.head()).cast::<T>() }
    }

    unsafe fn parts_mut(&mut self) -> (&mut ring::State<u32>, &mut [mem::MaybeUninit<T>]) {
        (&mut self.state, &mut self.block)
    }
}

// SAFETY: the exclusive loan excludes outstanding reservations and shared pool operations.
unsafe impl<T> RingEdit for ring::Pool<T> {
    type Item = T;

    unsafe fn first(&self) -> &T {
        unsafe { &*self.block.as_ptr().add(self.state.get().head()).cast::<T>() }
    }

    unsafe fn parts_mut(&mut self) -> (&mut ring::State<u32>, &mut [mem::MaybeUninit<T>]) {
        (self.state.get_mut(), &mut self.block)
    }
}
