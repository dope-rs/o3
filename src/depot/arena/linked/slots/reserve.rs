use std::{marker, mem};

use crate::depot::{
    self,
    arena::{linked, linked::slots},
    capacity,
};

/// Capacity retained by one input traversal, including its recycled slots.
pub struct Reserve<'a, T, Tag> {
    pub(super) store: &'a slots::Store<T>,
    pub(super) remaining: u32,
    domain: marker::PhantomData<fn(Tag) -> Tag>,
}

impl<'a, T, Tag> Reserve<'a, T, Tag> {
    pub(crate) fn try_new(
        store: &'a slots::Store<T>,
        count: capacity::Count,
    ) -> Result<Self, capacity::Shortage> {
        store.check(count)?;
        // SAFETY: this store just admitted the complete count.
        Ok(unsafe { Self::new(store, count) })
    }

    /// # Safety
    /// This exact store currently has at least `count` available slots.
    pub(crate) unsafe fn new(store: &'a slots::Store<T>, count: capacity::Count) -> Self {
        store.debit(count);
        Self {
            store,
            remaining: count.raw(),
            domain: marker::PhantomData,
        }
    }

    /// Consumes one proved outstanding reservation without repeating admission.
    pub fn claim(
        proof: depot::raw::Proof<&mut Self, linked::Available>,
        value: T,
    ) -> slots::Live<T, &'a slots::Store<T>, Tag> {
        let reserve = proof.into_inner();
        reserve.remaining = reserve.remaining.wrapping_sub(1);
        unsafe { slots::Live::claim(reserve.store, value) }
    }

    /// Returns this exact store's vacant slot to the traversal's reserved capacity.
    pub fn recycle(proof: Vacancy<'_, 'a, Self, T, Tag>) {
        let (reserve, slot) = proof.into_inner();
        // SAFETY: this proof transfers the slot back to this traversal's reserved count.
        let (store, index) = unsafe { slot.into_raw_parts() };
        let index = index.raw();
        store.recycle(index, unsafe { store.slot(index) }, false);
        reserve.remaining = reserve.remaining.wrapping_add(1);
    }
}

impl<T, Tag> Drop for Reserve<'_, T, Tag> {
    fn drop(&mut self) {
        self.store.refund(self.remaining);
    }
}

const _: () = assert!(mem::size_of::<Reserve<'static, u64, ()>>() == 2 * mem::size_of::<usize>());

type Vacancy<'s, 'a, S, T, Tag> =
    depot::raw::Proof<(&'s mut S, slots::Vacant<T, &'a slots::Store<T>, Tag>), linked::Same>;
