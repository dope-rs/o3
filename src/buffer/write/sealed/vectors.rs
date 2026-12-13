use crate::{
    alloc,
    buffer::{
        self,
        write::{self, Reserved, consume, sealed::Filled},
    },
};
use std::mem;

pub struct Suffix<'v, 's> {
    out: &'v mut Vec<u8>,
    input: &'s [u8],
}

impl<'v, 's> Suffix<'v, 's> {
    pub fn try_reserve(out: &'v mut Vec<u8>, input: &'s [u8]) -> Result<Self, alloc::Error> {
        alloc::Global.try_reserve(out, input.len())?;
        Ok(Self { out, input })
    }

    pub fn commit(self) -> &'v mut Vec<u8> {
        use buffer::raw::Transfer as _;

        let target = self.out.spare_capacity_mut().as_mut_ptr().cast();
        unsafe { self.input.copy_to(target) };
        Filled(self.out, self.input.len()).publish();
        self.out
    }

    pub(super) fn into_parts(self) -> (&'v mut Vec<u8>, &'s [u8]) {
        (self.out, self.input)
    }
}

/// Appends to one vector without exposing or removing its existing prefix.
#[derive(Debug)]
pub struct Append<'a> {
    pub(in crate::buffer::write) out: &'a mut Vec<u8>,
    start: usize,
}

impl<'a> Append<'a> {
    pub fn new(out: &'a mut Vec<u8>) -> Self {
        let start = out.len();
        Self { out, start }
    }

    pub fn try_fill(&mut self, len: usize, byte: u8) -> Result<(), alloc::Error> {
        alloc::Global.try_reserve(self.out, len)?;
        // SAFETY: the exclusive reservation covers all len bytes before publication.
        unsafe {
            self.out
                .spare_capacity_mut()
                .as_mut_ptr()
                .write_bytes(byte, len)
        };
        Filled(self.out, len).publish();
        Ok(())
    }

    pub fn into_mut(self) -> &'a mut [u8] {
        // SAFETY: exclusive ownership retains the saved initialized prefix for this loan.
        unsafe { self.out.get_unchecked_mut(self.start..) }
    }

    pub fn rollback(self) {
        self.out.truncate(self.start);
    }
}

impl write::Sink for Append<'_> {
    type Error = alloc::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.out.write_slice(bytes)
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        self.out.write_slices(slices)
    }
}

impl AsRef<[u8]> for Append<'_> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: nested writes cannot remove the append's initialized prefix.
        unsafe { self.out.get_unchecked(self.start..) }
    }
}

impl AsMut<[u8]> for Append<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        Append {
            out: self.out,
            start: self.start,
        }
        .into_mut()
    }
}

const _: () = {
    assert!(mem::size_of::<Append<'static>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Append<'static>>>() == mem::size_of::<Append<'static>>());
    assert!(!mem::needs_drop::<Append<'static>>());
};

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
    pub fn try_grow(out: &'a mut Vec<u8>, limit: L) -> Result<Self, alloc::Error> {
        Ok(Reserved::try_grow(out, limit)?.into_staged())
    }

    /// Reserves and retains an exact unpublished suffix in one admission.
    pub fn try_reserve(out: &'a mut Vec<u8>, limit: L) -> Result<Self, alloc::Error> {
        Ok(Reserved::try_reserve(out, limit)?.into_staged())
    }

    /// Publishes and returns only the initialized staged prefix under the original borrow.
    pub fn commit(self) -> &'a mut [u8] {
        Filled(self.out, self.len.into_usize()).publish()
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
    assert!(!mem::needs_drop::<Staged<'static>>());
    assert!(size_of::<Staged<'static, usize>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Staged<'static, usize>>>() == size_of::<Staged<'static, usize>>());
    assert!(!mem::needs_drop::<Staged<'static, usize>>());
};
