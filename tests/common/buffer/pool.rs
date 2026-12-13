use std::{
    alloc::{GlobalAlloc, Layout},
    cell::{BorrowError, Cell, RefCell},
};

use o3::{
    alloc,
    buffer::{
        self, pool,
        write::{
            Sink as _,
            consume::{self, Consume},
        },
    },
};

use crate::common::alloc::system::Tracker;

pub struct Prefix<'a, const N: usize>(pub &'a [u8; N]);

impl<const N: usize> Prefix<'_, N> {
    pub fn try_shift(
        self,
        mut cursor: pool::Cursor,
        count: usize,
    ) -> Result<pool::Cursor, consume::Error> {
        cursor.write_slice(self.0)?;
        cursor.try_consume(count)?;
        Ok(cursor)
    }

    pub fn fill(self, span: &mut impl buffer::raw::Target) {
        unsafe {
            span.spare()[..N].write_copy_of_slice(self.0);
            span.complete(N);
        }
    }
}

thread_local! {
    pub static REENTRANT: RefCell<Option<pool::Growing>> = const { RefCell::new(None) };
    static ARMED: Cell<(bool, Result<(), Error>)> = const { Cell::new((false, Ok(()))) };
}

#[derive(Debug)]
pub enum Error {
    Borrow(BorrowError),
    Allocation(alloc::Exhausted),
}

pub struct Reentrant;

impl Reentrant {
    pub fn on_alloc<T>(run: impl FnOnce() -> T) -> (T, Result<(), Error>) {
        let previous = ARMED.replace((true, Ok(())));
        let value = run();
        (value, ARMED.replace(previous).1)
    }

    fn before() {
        let (armed, mut observed) = ARMED.replace((false, Ok(())));
        if armed {
            observed = REENTRANT.with(|owner| {
                if let Some(owner) = owner.try_borrow().map_err(Error::Borrow)?.as_ref() {
                    drop(owner.try_borrow().map_err(Error::Allocation)?);
                }
                Ok(())
            });
        }
        ARMED.set((false, observed));
    }
}

// SAFETY: every request is forwarded unchanged to Tracker. The one-shot arm is
// cleared before accessing the retained pool, so nested allocation cannot reenter.
unsafe impl GlobalAlloc for Reentrant {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::before();
        unsafe { Tracker.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::before();
        unsafe { Tracker.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { Tracker.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        Self::before();
        unsafe { Tracker.realloc(pointer, layout, size) }
    }
}
