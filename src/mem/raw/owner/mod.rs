use std::{marker, mem::ManuallyDrop, ops, ptr};

use crate::mem::rc;

mod sealed;
pub(super) use sealed::Sealed;

/// One owning edge to an initialized, thread-local reference domain.
/// Moving the edge never moves its separately retained target.
#[derive(Debug)]
#[repr(transparent)]
pub struct Owner<T: crate::mem::raw::Target<W>, W: crate::mem::raw::Counter = u32> {
    pointer: ptr::NonNull<T>,
    ownership: marker::PhantomData<(T, W)>,
}

impl<T: crate::mem::raw::Target<W>, W: crate::mem::raw::Counter> Unpin for Owner<T, W> {}

impl<T: crate::mem::raw::Target<W>, W: crate::mem::raw::Counter> Owner<T, W> {
    /// # Safety
    /// `pointer` transfers exactly one live edge to its initialized target. The
    /// allocation and its count stay live until every edge is consumed.
    pub const unsafe fn from_raw(pointer: ptr::NonNull<T>) -> Self {
        Self {
            pointer,
            ownership: marker::PhantomData,
        }
    }

    pub const fn as_ptr(&self) -> ptr::NonNull<T> {
        self.pointer
    }

    /// Transfers this counted edge without running its finalizer.
    pub fn into_raw(self) -> ptr::NonNull<T> {
        ManuallyDrop::new(self).pointer
    }

    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        let pointer = self.pointer;
        // SAFETY: this owner retains one live edge throughout admission.
        unsafe { crate::mem::raw::Edge::<W>::try_retain(&**self) }?;
        // SAFETY: the successful retain issued exactly this additional edge.
        Ok(unsafe { Self::from_raw(pointer) })
    }
}

impl<T: crate::mem::raw::Target<W>, W: crate::mem::raw::Counter> ops::Deref for Owner<T, W> {
    type Target = T;

    fn deref(&self) -> &T {
        unsafe { self.pointer.as_ref() }
    }
}

impl<T: crate::mem::raw::Target<W>, W: crate::mem::raw::Counter> Drop for Owner<T, W> {
    fn drop(&mut self) {
        // SAFETY: Drop consumes this owner's counted edge exactly once.
        if let rc::Release::Last = unsafe { crate::mem::raw::Edge::<W>::release(&**self) } {
            // SAFETY: the last edge transfers the exact allocation to its finalizer.
            unsafe { T::destroy(self.pointer) };
        }
    }
}
