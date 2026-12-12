use std::{convert::Infallible, mem::MaybeUninit, num::NonZero, ptr, slice};

use crate::{
    alloc::{self, array},
    depot::{
        capacity,
        map::{
            Plan,
            keyed::pool::{Allot, Clear, Gone, Live, Lodging, Planned, Pool, Room},
        },
    },
};

pub struct Dense<T> {
    rows: array::raw::Block<MaybeUninit<T>, capacity::Count, u32>,
}

impl<T> Dense<T> {
    pub fn rows(&self) -> &[T] {
        unsafe { slice::from_raw_parts(self.rows.as_ptr().cast(), *self.rows.state() as usize) }
    }

    pub(in crate::depot::map::keyed) const fn extent(&self) -> capacity::Count {
        *self.rows.extent()
    }

    pub(in crate::depot::map::keyed) fn below(&self, bound: u32) -> Option<NonZero<u32>> {
        let len = *self.rows.state();
        if len < bound {
            NonZero::new(len + 1)
        } else {
            None
        }
    }

    pub(in crate::depot::map::keyed) unsafe fn next(&self) -> NonZero<u32> {
        unsafe { NonZero::new_unchecked(*self.rows.state() + 1) }
    }

    fn close(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        let at = (slot.slot().get() - 1) as usize;
        let len = *self.rows.state();
        let last = len - 1;
        let base = self.rows.as_mut_ptr().cast::<T>();
        unsafe { ptr::copy(base.add(last as usize), base.add(at), 1) };
        *self.rows.state_mut() = last;
        NonZero::new(len).filter(|from| *from != slot.slot())
    }
}

impl<T> Planned for Dense<T> {
    fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: array::raw::Block::try_new(plan.capacity(), 0)?,
        })
    }
}

impl<T> Clear for Dense<T> {
    fn clear(&mut self) {
        let len = *self.rows.state() as usize;
        let rows = ptr::slice_from_raw_parts_mut(self.rows.as_mut_ptr().cast::<T>(), len);
        *self.rows.state_mut() = 0;
        unsafe { ptr::drop_in_place(rows) };
    }
}

impl<T> Drop for Dense<T> {
    fn drop(&mut self) {
        let len = *self.rows.state() as usize;
        let rows = ptr::slice_from_raw_parts_mut(self.rows.as_mut_ptr().cast::<T>(), len);
        unsafe { ptr::drop_in_place(rows) };
    }
}

impl<T> Allot for Dense<T> {
    fn room(&self) -> Option<NonZero<u32>> {
        self.below(self.rows.extent().raw())
    }
}

impl<T> Pool for Dense<T> {
    type Record = T;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.rows.extent().get()
    }

    fn fill(&mut self, room: Room<Self>, record: T) {
        let slot = room.slot().get();
        let base = self.rows.as_mut_ptr().cast::<T>();
        unsafe { base.add((slot - 1) as usize).write(record) };
        *self.rows.state_mut() = slot;
    }

    fn live(&self, slot: Live<Self>) -> &T {
        let base = self.rows.as_ptr().cast::<T>();
        unsafe { &*base.add((slot.slot().get() - 1) as usize) }
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut T {
        let base = self.rows.as_mut_ptr().cast::<T>();
        unsafe { &mut *base.add((slot.slot().get() - 1) as usize) }
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let record = unsafe { ptr::from_ref(self.live(Live::new(slot.slot()))).read() };
        Gone {
            record,
            moved: self.close(slot),
        }
    }

    fn shed(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        unsafe { ptr::drop_in_place(self.live_mut(Live::new(slot.slot()))) };
        self.close(slot)
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        if slot.get() <= *self.rows.state() {
            Lodging::Listed
        } else {
            Lodging::Absent
        }
    }
}

const _: () = assert!(size_of::<Dense<u64>>() == 2 * size_of::<usize>());
