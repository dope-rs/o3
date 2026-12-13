use std::{mem, ptr};

use crate::alloc::{self, tail};

/// Sole ownership of the initialized header and tail.
#[repr(transparent)]
pub struct Block<H, T, N: alloc::raw::TailExtent = usize> {
    pub(in crate::alloc::tail::raw) pointer: ptr::NonNull<tail::raw::Prefix<H, T, N>>,
}

impl<H, T, N: alloc::raw::TailExtent> Block<H, mem::MaybeUninit<T>, N> {
    pub(crate) fn retire(
        self,
    ) -> (
        ptr::NonNull<H>,
        tail::raw::Uninit<H, mem::MaybeUninit<T>, N>,
    ) {
        let layout = tail::raw::View::new(&self).len_proof();
        let memory = mem::ManuallyDrop::new(self).pointer;
        (memory.cast(), tail::raw::Uninit { memory, layout })
    }

    /// # Safety
    /// Every tail slot contains an initialized T.
    pub(crate) unsafe fn assume_init(self) -> Block<H, T, N> {
        Sealed(self).finish()
    }
}

pub(in crate::alloc::tail::raw) struct Sealed<B>(pub(in crate::alloc::tail::raw) B);

impl<H, T, N: alloc::raw::TailExtent> Sealed<Block<H, mem::MaybeUninit<T>, N>> {
    pub(in crate::alloc::tail::raw) fn finish(self) -> Block<H, T, N> {
        Block {
            pointer: self.0.into_raw().cast(),
        }
    }
}

impl<H, T, N: alloc::raw::TailExtent> Block<H, T, N> {
    pub(crate) fn extent(&self) -> N {
        tail::raw::View::new(self).len_proof().extent()
    }

    pub(crate) fn into_raw(self) -> ptr::NonNull<H> {
        mem::ManuallyDrop::new(self).pointer.cast()
    }

    pub(crate) unsafe fn from_raw(pointer: ptr::NonNull<H>) -> Self {
        Self {
            pointer: pointer.cast(),
        }
    }

    pub fn header_mut(&mut self) -> &mut H {
        // SAFETY: exclusive ownership covers the initialized header.
        unsafe { &mut (*self.pointer.as_ptr()).header }
    }

    pub fn parts_mut(&mut self) -> (&mut H, &mut [T]) {
        let (_, tail) = tail::raw::View::new(self).parts();
        // SAFETY: the header and initialized tail are disjoint in this exclusive allocation.
        unsafe { (&mut (*self.pointer.as_ptr()).header, &mut *tail) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        self.parts_mut().1
    }
}

impl<H, T, N: alloc::raw::TailExtent> Drop for Block<H, T, N> {
    fn drop(&mut self) {
        let (layout, tail) = tail::raw::View::new(self).parts();
        // SAFETY: this is the sole destruction right. The header remains live until the
        // last tail element is gone; its destructor runs before deallocation.
        unsafe {
            ptr::drop_in_place(tail);
            ptr::drop_in_place(self.pointer.as_ptr());
        }
        drop(tail::raw::Uninit {
            memory: self.pointer,
            layout,
        });
    }
}
