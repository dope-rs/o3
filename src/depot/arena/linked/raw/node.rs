use crate::depot::arena::linked;
use std::{cell, mem};

#[repr(C)]
#[derive(Debug)]
pub struct Node<T> {
    pub(in crate::depot::arena::linked) value: cell::UnsafeCell<mem::MaybeUninit<T>>,
    pub(in crate::depot::arena::linked) next: cell::Cell<u32>,
}

impl<T> Node<T> {
    pub(crate) fn value_ptr(&self) -> *mut T {
        self.value.get().cast()
    }

    /// # Safety
    /// The caller keeps this slot's value initialized and shared for the returned borrow.
    pub(in crate::depot::arena::linked) unsafe fn value(&self) -> &T {
        unsafe { &*self.value_ptr() }
    }

    pub(crate) fn next<Tag>(&self) -> linked::raw::Index<Tag> {
        linked::raw::Index::new(self.next.get())
    }

    /// # Safety
    /// The caller exclusively initializes this unpublished slot. Its value and link
    /// must both be initialized before extending the live prefix.
    pub(crate) unsafe fn parts(node: *mut Self) -> (*mut T, *mut u32) {
        unsafe {
            (
                (&raw mut (*node).value).cast(),
                (&raw mut (*node).next).cast(),
            )
        }
    }

    /// # Safety
    /// The caller owns this uninitialized slot and establishes its next before publication.
    pub(crate) unsafe fn write(node: *mut Self, value: T, next: u32) {
        let (slot, link) = unsafe { Self::parts(node) };
        unsafe {
            slot.write(value);
            link.write(next);
        }
    }

    pub(crate) const fn vacant(index: u32) -> Self {
        Self {
            value: cell::UnsafeCell::new(mem::MaybeUninit::uninit()),
            next: cell::Cell::new(index),
        }
    }
}
