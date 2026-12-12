use std::{ops, ptr};

use crate::{
    alloc,
    mem::{self, rc},
};

/// One fallible, thread-local owning edge to a separately allocated value.
#[repr(transparent)]
pub struct Boxed<T, W: mem::raw::Counter = u32> {
    inner: mem::raw::Owner<Header<T, W>, W>,
}

struct Header<T, W: mem::raw::Counter> {
    count: mem::raw::Count<W>,
    value: T,
}

impl<T, W: mem::raw::Counter> Boxed<T, W> {
    pub fn try_new(value: T) -> Result<Self, alloc::Exhausted> {
        let header: Box<_> = alloc::BoxExt::try_new(Header {
            count: mem::raw::Count::one(),
            value,
        })?;
        // SAFETY: the allocation transfers its sole initialized reference.
        let inner = unsafe { mem::raw::Owner::from_raw(ptr::NonNull::from(Box::leak(header))) };
        Ok(Self { inner })
    }

    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            inner: self.inner.try_clone()?,
        })
    }
}

impl<T, W: mem::raw::Counter> ops::Deref for Boxed<T, W> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.inner.value
    }
}

// SAFETY: every owning edge uses the same private count in this stable allocation.
unsafe impl<T, W: mem::raw::Counter> mem::raw::Edge<W> for Header<T, W> {
    fn count(&self) -> &mem::raw::Count<W> {
        &self.count
    }
}

// SAFETY: the final edge owns the complete original Box and its value.
unsafe impl<T, W: mem::raw::Counter> mem::raw::Target<W> for Header<T, W> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: no other edge or borrow survives the final release.
        drop(unsafe { Box::from_raw(pointer.as_ptr()) });
    }
}
