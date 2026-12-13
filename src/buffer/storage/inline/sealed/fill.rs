use std::mem;

use crate::buffer::{bytes::bounded::Value, storage::inline, write};

/// A cleared inline owner with a compile-time remaining write bound.
pub struct Fill<'a, const LEFT: usize, L = u16> {
    output: &'a mut [u8; LEFT],
    len: &'a mut L,
}

impl<'a, const LEFT: usize, L: crate::buffer::raw::Length> Fill<'a, LEFT, L> {
    pub fn new(target: &'a mut inline::Bytes<LEFT, L>) -> Self {
        target.len = L::ZERO;
        Self {
            output: &mut target.bytes,
            len: &mut target.len,
        }
    }

    pub fn write<const MAX: usize, const NEXT: usize>(
        self,
        source: Value<&[u8], MAX>,
    ) -> (Fill<'a, NEXT, L>, &'a mut [u8]) {
        let pointer = self.output.as_mut_ptr();
        // SAFETY: len <= MAX <= LEFT. The written prefix and NEXT-byte suffix are disjoint
        // regions of this consuming exclusive array loan, and neither outlives that loan.
        let (written, output) = unsafe {
            let written = write::raw::fill::<LEFT, MAX, NEXT, L>((self.len, pointer), source);
            let next = pointer.add(written.len()).cast::<[u8; NEXT]>();
            (&mut *written, &mut *next)
        };
        (
            Fill {
                output,
                len: self.len,
            },
            written,
        )
    }

    /// Writes the final bounded source and releases the remaining output borrow.
    pub fn finish(self, source: Value<&[u8], LEFT>) {
        let _ = self.write::<LEFT, 0>(source);
    }
}

const _: () = assert!(mem::size_of::<Fill<'_, 284>>() == 2 * mem::size_of::<usize>());
