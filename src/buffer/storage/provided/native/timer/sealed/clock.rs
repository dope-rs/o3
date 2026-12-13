use std::{
    cell::{Cell, UnsafeCell},
    ptr,
    time::Instant,
};

use crate::{
    buffer::storage::provided::{self, native},
    depot::heap::leased,
};

pub struct Clock<C, W: Copy> {
    state: C,
    pub(super) timers: UnsafeCell<leased::Storage<Instant, Cell<Option<W>>>>,
}

impl<C, W: Copy> Clock<C, W> {
    pub fn new(state: C, timers: leased::Storage<Instant, Cell<Option<W>>>) -> Self {
        Self {
            state,
            timers: UnsafeCell::new(timers),
        }
    }

    pub fn state(&self) -> &C {
        &self.state
    }

    pub(super) fn earliest(&self) -> Option<Instant> {
        // SAFETY: no other command runs while copying this thread's root priority.
        unsafe { &*self.timers.get() }.peek().copied()
    }
}

impl<C, S, W: Copy> provided::raw::Arena<(), Clock<(C, S), W>, native::raw::Ring> {
    pub fn into_pool(self) -> C {
        let (mut header, owner) = self.entries.retire();
        let pool = unsafe {
            let Clock {
                state: (pool, other),
                timers,
            } = &mut header.as_mut().context;
            let pool = ptr::read(pool);
            ptr::drop_in_place(other);
            ptr::drop_in_place(timers);
            pool
        };
        drop(owner);
        pool
    }
}
