use crate::{
    base::{
        marker::ThreadBound,
        num::{self, bounded},
    },
    depot::{
        self,
        arena::slab::external::{sealed::Slot, shared},
        capacity,
        queue::indexed::{exact, fifo},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Address<const END: u32> {
    pub local: bounded::raw::NonZeroU32<1, END>,
    pub physical: bounded::raw::NonZeroU32<1, END>,
    pub thread: ThreadBound,
}

unsafe impl<const END: u32> depot::raw::Address for Address<END> {
    fn index(self) -> usize {
        self.local.into_usize() - 1
    }
}

pub struct Paired<T, G: num::Step, Tag, R> {
    slots: shared::Storage<T, G, Tag>,
    queue: fifo::List<R>,
}

pub struct Position<'a, T, G: num::Step, Tag, R: Copy + Eq> {
    pub slot: Slot<'a, T, G, Tag>,
    pub retry: exact::Entry<'a, R>,
}

impl<T, G: num::Step, Tag, R: Copy + Eq> Paired<T, G, Tag, R> {
    pub fn try_new(count: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            slots: shared::Storage::try_new(count)?,
            queue: fifo::List::try_count(count)?,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn has_retries(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn at(&mut self, index: u32) -> Option<Position<'_, T, G, Tag, R>> {
        let retry = self.queue.try_entry(index).ok()?;
        Some(Position::new(&self.slots, retry))
    }

    pub fn pop(&mut self) -> Option<(Position<'_, T, G, Tag, R>, R)> {
        let (live, value) = self.queue.pop()?;
        let retry = depot::raw::Project::project(live);
        Some((Position::new(&self.slots, retry), value))
    }
}

impl<'a, T, G: num::Step, Tag, R: Copy + Eq> Position<'a, T, G, Tag, R> {
    fn new(slots: &'a shared::Storage<T, G, Tag>, retry: exact::Entry<'a, R>) -> Self {
        let slot = unsafe { depot::raw::Proof::initialized((slots, retry.index().raw())) };
        Self { slot, retry }
    }
}
