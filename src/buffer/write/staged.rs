use write::{Reserved, consume};

use crate::buffer::{self, write};

/// Retains a vector's reserved suffix without publishing bytes until `commit`.
#[derive(Debug)]
#[must_use = "call commit to publish initialized bytes"]
pub struct Staged<'a, L = u32> {
    pub(in crate::buffer::write) out: &'a mut Vec<u8>,
    pub(in crate::buffer::write) len: L,
    pub(in crate::buffer::write) capacity: L,
}

impl<'a, L: buffer::raw::Length> Staged<'a, L> {
    /// Grows exactly as needed and retains the admitted unpublished suffix.
    pub fn try_grow(out: &'a mut Vec<u8>, limit: L) -> Result<Self, crate::alloc::Error> {
        Ok(Reserved::try_grow(out, limit)?.into_staged())
    }

    /// Reserves and retains an exact unpublished suffix in one admission.
    pub fn try_reserve(out: &'a mut Vec<u8>, limit: L) -> Result<Self, crate::alloc::Error> {
        Ok(Reserved::try_reserve(out, limit)?.into_staged())
    }

    /// Publishes and returns only the initialized staged prefix under the original borrow.
    pub fn commit(self) -> &'a mut [u8] {
        write::raw::commit(self)
    }

    pub fn len(&self) -> usize {
        self.len.into_usize()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn capacity(&self) -> usize {
        self.capacity.into_usize()
    }

    /// Admits a fully initialized suffix without publishing it.
    pub fn try_complete(self) -> Result<Self, consume::Error> {
        consume::Error::check(self.capacity(), self.len())?;
        Ok(self)
    }
}

const _: () = {
    assert!(size_of::<Staged<'static>>() == size_of::<usize>() + 2 * size_of::<u32>());
    assert!(size_of::<Option<Staged<'static>>>() == size_of::<Staged<'static>>());
    assert!(!std::mem::needs_drop::<Staged<'static>>());
    assert!(size_of::<Staged<'static, usize>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Staged<'static, usize>>>() == size_of::<Staged<'static, usize>>());
    assert!(!std::mem::needs_drop::<Staged<'static, usize>>());
};
