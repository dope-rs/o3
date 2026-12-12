//! Borrowed scatter fixtures.

use std::{cell::Cell, mem::MaybeUninit};

use o3::buffer::{self, write};

pub struct Source<'a>(pub &'a [u8], pub &'a Cell<Option<usize>>);

// SAFETY: the source retains the exact immutable bytes it writes, and writes
// the complete prefix without reading or retaining the destination.
unsafe impl buffer::raw::Initializer for &Source<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }

    unsafe fn initialize(self, target: &mut [MaybeUninit<u8>]) {
        crate::common::bump(self.1);
        // SAFETY: the caller admits this exact length in a disjoint destination.
        unsafe {
            target
                .as_mut_ptr()
                .cast::<u8>()
                .copy_from_nonoverlapping(self.0.as_ptr(), self.0.len())
        };
    }
}

pub struct Pair;

// SAFETY: the two immutable fragments write at most four bytes.
unsafe impl write::raw::Bounded for Pair {
    fn limit(&self) -> usize {
        5
    }

    fn write<W: write::Sink>(&self, out: &mut W) -> Result<(), W::Error> {
        out.write_pair(b"ab", b"cd")
    }
}

pub struct Placed<'a> {
    pub body: Source<'a>,
    pub tail: &'a [u8],
    pub slack: usize,
}

unsafe impl write::raw::Bounded for Placed<'_> {
    fn limit(&self) -> usize {
        self.body.0.len() + self.tail.len() + self.slack
    }

    fn write<W: write::Init>(&self, out: &mut W) -> Result<(), W::Error> {
        out.try_init(&self.body)?;
        out.write_slice(self.tail)
    }
}
