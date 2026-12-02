use std::{borrow::BorrowMut, mem::MaybeUninit, slice::from_raw_parts_mut};

use write::{Reserved, consume};

use crate::buffer::{self, write};
use crate::mem::Rejected;

/// # Safety
/// Exclusively retain `len` initialized bytes beyond the unchanged vector length, within capacity.
pub(in crate::buffer::write) unsafe fn publish_suffix(out: &mut Vec<u8>, len: usize) -> &mut [u8] {
    let start = out.len();
    // SAFETY: the caller retained this initialized suffix within capacity.
    unsafe { out.set_len(start + len) };
    // SAFETY: publication cannot reallocate; this initialized suffix retains out's
    // exclusive borrow. An empty suffix uses the valid end or dangling empty pointer.
    unsafe { buffer::raw::range_mut(out.as_mut_ptr(), start, len) }
}

/// Retains a vector's reserved suffix without publishing bytes until `commit`.
#[derive(Debug)]
#[must_use = "call commit to publish initialized bytes"]
pub struct Staged<B, L = u32> {
    pub(in crate::buffer::write) out: B,
    pub(in crate::buffer::write) len: L,
    pub(in crate::buffer::write) capacity: L,
}

impl<'a, L: buffer::raw::Length> Staged<&'a mut Vec<u8>, L> {
    /// Grows exactly as needed and retains the admitted unpublished suffix.
    pub fn try_grow(out: &'a mut Vec<u8>, limit: L) -> Result<Self, crate::alloc::Error> {
        Ok(Reserved::try_grow(out, limit)?.into_staged())
    }

    /// Reserves and retains an exact unpublished suffix in one admission.
    pub fn try_reserve(out: &'a mut Vec<u8>, limit: L) -> Result<Self, crate::alloc::Error> {
        Ok(Reserved::try_reserve(out, limit)?.into_staged())
    }

    /// Admits an exact suffix limit without allocating or changing the vector.
    pub fn try_new(out: &'a mut Vec<u8>, limit: L) -> Result<Self, consume::Error> {
        Ok(Reserved::try_new(out, limit)?.into_staged())
    }

    /// Publishes and returns only the initialized staged prefix under the original borrow.
    pub fn commit(self) -> &'a mut [u8] {
        let len = self.len();
        // SAFETY: admission bounds the suffix by this retained vector's capacity;
        // consuming the stage transfers its exclusive initialized prefix for 'a.
        unsafe { publish_suffix(self.out, len) }
    }
}

impl<L: buffer::raw::Length> TryFrom<(Vec<u8>, L)> for Staged<Vec<u8>, L> {
    type Error = Rejected<Vec<u8>, crate::alloc::Error>;

    fn try_from((mut out, limit): (Vec<u8>, L)) -> Result<Self, Self::Error> {
        if let Err(error) = crate::alloc::VecExt::try_grow(&mut out, limit.into_usize()) {
            return Err(Rejected::new(out, error));
        }
        Ok(Self {
            out,
            len: L::ZERO,
            capacity: limit,
        })
    }
}

impl<L: buffer::raw::Length> Staged<Vec<u8>, L> {
    pub fn try_with(limit: L) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            out: crate::alloc::VecExt::<u8>::try_new(limit.into_usize())?,
            len: L::ZERO,
            capacity: limit,
        })
    }

    pub fn commit(mut self) -> Vec<u8> {
        let len = self.len();
        // SAFETY: this owner retains its complete initialized suffix until publication.
        unsafe { publish_suffix(&mut self.out, len) };
        self.out
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.out
    }
}

impl<B: BorrowMut<Vec<u8>>, L: buffer::raw::Length> Staged<B, L> {
    pub fn len(&self) -> usize {
        self.len.into_usize()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn capacity(&self) -> usize {
        self.capacity.into_usize()
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        let len = self.len();
        let out: &mut Vec<u8> = self.out.borrow_mut();
        // SAFETY: this stage exclusively retains its initialized unpublished suffix.
        unsafe { buffer::raw::range_mut(out.as_mut_ptr(), out.len(), len) }
    }

    /// Admits a fully initialized suffix without publishing it.
    pub fn try_complete(self) -> Result<Self, consume::Error> {
        consume::Error::check(self.capacity(), self.len())?;
        Ok(self)
    }

    fn spare_parts(&mut self) -> (&mut L, &mut [MaybeUninit<u8>]) {
        let used = self.len();
        let capacity = self.capacity();
        let vector: &mut Vec<u8> = self.out.borrow_mut();
        let start = vector.len() + used;
        // SAFETY: the reservation retains this suffix within its admitted capacity.
        let out =
            unsafe { from_raw_parts_mut(vector.as_mut_ptr().add(start).cast(), capacity - used) };
        (&mut self.len, out)
    }
}

impl<B: BorrowMut<Vec<u8>>, L: buffer::raw::Length> write::Sink for Staged<B, L> {
    type Error = consume::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        // SAFETY: the reservation retains this original count and bounded suffix.
        unsafe { write::raw::try_slice(self.spare_parts(), bytes) }
    }

    fn write_slices<const S: usize>(&mut self, slices: [&[u8]; S]) -> Result<(), Self::Error> {
        // SAFETY: the reservation retains this original count and bounded suffix.
        unsafe { write::raw::try_append(self.spare_parts(), slices) }
    }
}

impl<B: BorrowMut<Vec<u8>>, L: buffer::raw::Length> write::Init for Staged<B, L> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        // SAFETY: the reservation retains this original count and bounded suffix.
        unsafe { write::raw::try_initialize(self.spare_parts(), source) }
    }
}

const _: () = {
    assert!(size_of::<Staged<&'static mut Vec<u8>>>() == size_of::<usize>() + 2 * size_of::<u32>());
    assert!(
        size_of::<Option<Staged<&'static mut Vec<u8>>>>()
            == size_of::<Staged<&'static mut Vec<u8>>>()
    );
    assert!(!std::mem::needs_drop::<Staged<&'static mut Vec<u8>>>());
    assert!(size_of::<Staged<&'static mut Vec<u8>, usize>>() == 3 * size_of::<usize>());
    assert!(
        size_of::<Option<Staged<&'static mut Vec<u8>, usize>>>()
            == size_of::<Staged<&'static mut Vec<u8>, usize>>()
    );
    assert!(!std::mem::needs_drop::<Staged<&'static mut Vec<u8>, usize>>());
};

// SAFETY: the vector's unchanged length selects the stage's exclusive suffix;
// its staged count advances only after these exact bytes are initialized.
unsafe impl<B: BorrowMut<Vec<u8>>> buffer::raw::Prefix for Staged<B, u32> {
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32) {
        let out: &Vec<u8> = self.out.borrow();
        // SAFETY: the vector's original initialized length is within its allocation.
        let pointer = unsafe { out.as_ptr().add(out.len()) };
        (pointer.cast_mut().cast(), self.len)
    }
}

// SAFETY: the retained vector cannot grow or publish during this stage. Its
// admitted suffix is exclusive, isize-bounded and disjoint from the staged count.
unsafe impl<B: BorrowMut<Vec<u8>>> buffer::raw::Exclusive for Staged<B, u32> {
    fn as_mut_ptr(&mut self) -> *mut MaybeUninit<u8> {
        let out: &mut Vec<u8> = self.out.borrow_mut();
        let start = out.len();
        // SAFETY: the unchanged original length selects the admitted suffix.
        let pointer = unsafe { out.as_mut_ptr().add(start) };
        pointer.cast()
    }

    fn len_mut(&mut self) -> &mut u32 {
        &mut self.len
    }

    fn capacity(&self) -> u32 {
        self.capacity
    }
}
