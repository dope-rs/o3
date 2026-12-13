use std::{marker::PhantomData, ptr::NonNull};

use crate::depot::heap::{self, leased::Slot};

pub(super) mod storage;

struct Planes<'a, P> {
    slots: NonNull<Slot>,
    ranks: NonNull<P>,
    states: NonNull<u32>,
    len: u32,
    loan: PhantomData<&'a mut P>,
}

impl<P> Planes<'_, P> {
    unsafe fn take(&self, spot: u32) -> (Slot, P) {
        let index = spot as usize;
        unsafe { (self.slots.add(index).read(), self.ranks.add(index).read()) }
    }

    unsafe fn place(&self, spot: u32, slot: Slot, priority: P) {
        unsafe {
            self.slots.add(spot as usize).write(slot);
            self.ranks.add(spot as usize).write(priority);
            self.states.add(slot.into_usize()).write(spot);
        }
    }
}

impl<P: Ord> heap::raw::Source for Planes<'_, P> {
    type Rank<'a>
        = heap::raw::Tied<'a, P, &'a Slot>
    where
        Self: 'a;

    fn len(&self) -> u32 {
        self.len
    }

    unsafe fn rank(&self, spot: u32) -> Self::Rank<'_> {
        let index = spot as usize;
        unsafe {
            heap::raw::Tied(
                self.ranks.add(index).as_ref(),
                self.slots.add(index).as_ref(),
            )
        }
    }

    unsafe fn shift(&self, from: u32, to: u32) {
        // SAFETY: Source moves one member into the unique hole with its inverse.
        unsafe {
            let (slot, priority) = self.take(from);
            self.place(to, slot, priority);
        }
    }
}
