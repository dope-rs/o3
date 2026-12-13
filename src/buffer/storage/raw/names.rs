use std::{mem::MaybeUninit, num::NonZero};

use crate::{alloc, base::marker::ThreadBound, buffer::storage};

pub struct Names<const N: usize, const LEN: usize, const KIND: usize, const NAME: usize> {
    bytes: Box<[MaybeUninit<u8>; N]>,
    offset: usize,
    filled: usize,
    _bound: ThreadBound,
}

impl<const N: usize, const LEN: usize, const KIND: usize, const NAME: usize>
    Names<N, LEN, KIND, NAME>
{
    pub fn try_new() -> Result<Self, alloc::Exhausted> {
        const {
            assert!(LEN + size_of::<u16>() <= NAME);
            assert!(KIND < NAME && NAME < N);
        }
        Ok(Self {
            bytes: alloc::Global.try_fixed()?,
            offset: 0,
            filled: 0,
            _bound: ThreadBound::NEW,
        })
    }

    pub fn entry(&mut self) -> Result<(u8, &std::ffi::CStr), storage::raw::Refill<&mut Self>> {
        if self.offset == self.filled {
            return Err(storage::raw::Refill(self));
        }
        Ok(self.record(self.offset))
    }

    fn record(&mut self, start: usize) -> (u8, &std::ffi::CStr) {
        unsafe {
            let head = self.bytes.as_ptr().add(start).cast::<u8>();
            let len = head.add(LEN).cast::<NonZero<u16>>().read_unaligned();
            self.offset = start + usize::from(len.get());
            let kind = head.add(KIND).read();
            (kind, std::ffi::CStr::from_ptr(head.add(NAME).cast()))
        }
    }
}

impl<'a, const N: usize, const LEN: usize, const KIND: usize, const NAME: usize>
    storage::raw::Refill<&'a mut Names<N, LEN, KIND, NAME>>
{
    pub fn buffer(&mut self) -> &mut [MaybeUninit<u8>; N] {
        &mut self.0.bytes
    }

    /// # Safety
    /// The first count bytes fit and contain whole records with initialized positive native u16 extents, kinds and in-record terminated names at the declared offsets.
    pub unsafe fn commit(self, count: NonZero<usize>) -> (u8, &'a std::ffi::CStr) {
        self.0.filled = count.get();
        self.0.record(0)
    }
}
