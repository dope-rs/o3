use std::{marker::PhantomData, ptr};

use crate::alloc::{self, tail};

/// Pointer-sized borrow retaining provenance over the entire allocation.
#[repr(transparent)]
pub struct View<'a, H, T, N: alloc::raw::TailExtent = usize> {
    pointer: ptr::NonNull<tail::raw::Prefix<H, T, N>>,
    borrow: PhantomData<&'a tail::raw::Block<H, T, N>>,
}

impl<'a, H, T, N: alloc::raw::TailExtent> View<'a, H, T, N> {
    pub fn new(block: &'a tail::raw::Block<H, T, N>) -> Self {
        Self {
            pointer: block.pointer,
            borrow: PhantomData,
        }
    }

    /// # Safety
    /// This pointer retains the entire exact initialized allocation for `'a`.
    pub(crate) unsafe fn from_raw(pointer: ptr::NonNull<u8>) -> Self {
        Self {
            pointer: pointer.cast(),
            borrow: PhantomData,
        }
    }

    pub(crate) const fn as_ptr(&self) -> ptr::NonNull<u8> {
        self.pointer.cast()
    }

    fn prefix(self) -> &'a tail::raw::Prefix<H, T, N> {
        // SAFETY: the view borrows this initialized prefix for its entire lifetime.
        unsafe { self.pointer.as_ref() }
    }

    pub(in crate::alloc) fn data(&self) -> ptr::NonNull<T> {
        // SAFETY: the allocation retains the admitted offset, also when the tail is empty.
        unsafe { self.pointer.byte_add(tail::Plan::<H, T, N>::OFFSET).cast() }
    }

    pub(in crate::alloc::tail::raw) fn parts(self) -> (tail::Plan<H, T, N>, *mut [T]) {
        let plan = self.len_proof();
        (
            plan,
            ptr::slice_from_raw_parts_mut(self.data().as_ptr(), plan.value.len()),
        )
    }

    pub(crate) fn len_proof(self) -> tail::Plan<H, T, N> {
        self.prefix().plan
    }

    pub fn header(self) -> &'a H {
        &self.prefix().header
    }

    pub fn len(self) -> usize {
        self.len_proof().value.len()
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn as_slice(&self) -> &'a [T] {
        // SAFETY: the retained extent covers the initialized, immutably borrowed tail.
        unsafe { &*self.parts().1 }
    }
}

impl<H, T, N: alloc::raw::TailExtent> Clone for View<'_, H, T, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H, T, N: alloc::raw::TailExtent> Copy for View<'_, H, T, N> {}
