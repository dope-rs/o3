use std::borrow::BorrowMut;

use write::{Reserved, consume};

use crate::buffer::{self, write};
use crate::mem::Rejected;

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
        write::raw::commit(self)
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

    pub fn commit(self) -> Vec<u8> {
        write::raw::finish(self)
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
        write::raw::staged_bytes(self)
    }

    /// Admits a fully initialized suffix without publishing it.
    pub fn try_complete(self) -> Result<Self, consume::Error> {
        consume::Error::check(self.capacity(), self.len())?;
        Ok(self)
    }
}

impl<B: BorrowMut<Vec<u8>>, L: buffer::raw::Length> write::Init for Staged<B, L> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        write::raw::initialize(self, source)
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
