use std::{mem::MaybeUninit, num, slice};

use crate::buffer::{self, write, write::consume::Error};

/// Exact-length staged write shortfall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Gap(num::NonZero<u32>, u32);

/// A staged span retaining its parent writer until publication.
#[must_use = "commit the initialized span to publish bytes"]
pub struct Writer<'writer, 'target> {
    spare: &'writer mut write::Spare<'target>,
    limit: u32,
    len: u32,
}

impl Gap {
    pub(in crate::buffer) fn check(expected: u32, actual: u32) -> Result<(), Self> {
        if let Some(expected) = num::NonZero::new(expected)
            && actual < expected.get()
        {
            return Err(Self(expected, actual));
        }
        Ok(())
    }

    pub const fn into_parts(self) -> (num::NonZero<u32>, u32) {
        (self.0, self.1)
    }
}

impl<'target> write::Spare<'target> {
    #[inline]
    pub fn bounded(&mut self) -> Writer<'_, 'target> {
        let limit = self.remaining() as u32;
        Writer {
            spare: self,
            limit,
            len: 0,
        }
    }
}

impl<'writer, 'target> Writer<'writer, 'target> {
    fn spare_parts(&mut self) -> (&mut u32, &mut [MaybeUninit<u8>]) {
        let start = self.spare.len() + self.len as usize;
        // SAFETY: the parent retains its original suffix throughout this local stage.
        let out = unsafe {
            slice::from_raw_parts_mut(
                self.spare.pointer.as_ptr().add(start),
                (self.limit - self.len) as usize,
            )
        };
        (&mut self.len, out)
    }

    pub fn commit(self) {
        self.spare.len += self.len;
    }
}

impl write::Init for Writer<'_, '_> {
    fn try_init<I: buffer::raw::Initializer + ?Sized>(&mut self, source: &I) -> Result<(), Error> {
        write::try_initialize(self.spare_parts(), source)
    }
}

impl write::Sink for Writer<'_, '_> {
    type Error = Error;

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        write::try_append(self.spare_parts(), slices)
    }
}

const _: () = assert!(size_of::<Gap>() == size_of::<u64>());
const _: () = assert!(size_of::<Option<Gap>>() == size_of::<u64>());
const _: () = assert!(size_of::<Result<(), Gap>>() == size_of::<u64>());
const _: () = assert!(size_of::<Writer<'static, 'static>>() == size_of::<usize>() * 2);
