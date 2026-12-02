use crate::buffer::{pool::owners, storage::regions};

use std::{marker, mem, ptr};

use crate::{buffer, buffer::pool, mem::rc};

/// One exact live pool-slot edge with its backing and root mode preserved.
#[derive(Debug)]
#[repr(transparent)]
pub struct Edge<K: crate::buffer::raw::Backing = owners::Plain, M = pool::Owned> {
    ptr: ptr::NonNull<regions::Prefix>,
    mode: marker::PhantomData<(K, M)>,
}

impl<K: crate::buffer::raw::Backing, M> Edge<K, M> {
    pub(in crate::buffer) fn into_raw(self) -> ptr::NonNull<regions::Prefix> {
        let this = mem::ManuallyDrop::new(self);
        this.ptr
    }
}

impl<K: crate::buffer::raw::Backing, M> Drop for Edge<K, M> {
    fn drop(&mut self) {
        // SAFETY: Edge owns exactly one live pool-slot prefix edge.
        drop(unsafe { crate::mem::raw::Owner::<owners::Slot<K>>::from_raw(self.ptr.cast()) });
    }
}

// SAFETY: retaining Edge creates one edge for the same exact pool slot and
// preserves both its backing kind and root-mode lifetime.
unsafe impl<K: crate::buffer::raw::Backing, M> buffer::raw::Retain for Edge<K, M> {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        use crate::mem::raw::Edge;

        // SAFETY: the borrowed Edge proves this slot prefix is active.
        unsafe { self.ptr.as_ref().try_retain() }?;
        Ok(Self {
            ptr: self.ptr,
            mode: marker::PhantomData,
        })
    }
}

const _: () = {
    assert!(size_of::<Option<Edge>>() == size_of::<usize>());
    assert!(size_of::<Option<Edge<owners::Plain, pool::Borrowed<'_>>>>() == size_of::<usize>());
    assert!(size_of::<Option<Edge<owners::Resident<'_>>>>() == size_of::<usize>());
};

impl<K: crate::buffer::raw::Backing, M> buffer::Residency for Option<Edge<K, M>> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, |owner| {
            // SAFETY: Edge retains this exact active pool-slot prefix.
            unsafe { owners::capacity_of::<K>(owner.ptr.cast()) }.get() as usize
        })
    }
}

impl<K: crate::buffer::raw::Backing, M, S> From<pool::Span<K, M, S>> for Edge<K, M> {
    fn from(span: pool::Span<K, M, S>) -> Self {
        use crate::mem::raw::Edge as _;

        let span = mem::ManuallyDrop::new(span);
        let slot = span.slots.ptr(span.key);
        if !K::COUNTED {
            // SAFETY: consuming this unique span publishes its first counted edge.
            unsafe { slot.as_ref().activate() };
        }
        Self {
            ptr: slot.cast(),
            mode: marker::PhantomData,
        }
    }
}
