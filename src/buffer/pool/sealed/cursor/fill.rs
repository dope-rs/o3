use crate::buffer::{bytes::bounded::Value, pool, pool::owners, write};

/// A cleared fixed-width cursor with a compile-time remaining write bound.
pub struct Fill<'a, const CAP: usize, const LEFT: usize = CAP> {
    target: &'a mut pool::Cursor<pool::Width<CAP>>,
}

impl<'a, const CAP: usize> Fill<'a, CAP> {
    pub fn new(target: &'a mut pool::Cursor<pool::Width<CAP>>) -> Self {
        target.clear();
        Self { target }
    }
}

impl<'a, const CAP: usize, const LEFT: usize> Fill<'a, CAP, LEFT> {
    pub fn write<const MAX: usize, const NEXT: usize>(
        self,
        source: Value<&[u8], MAX>,
    ) -> (Fill<'a, CAP, NEXT>, &'a mut [u8]) {
        let span = &mut self.target.lease;
        let pointer = owners::raw::Ptr::data(span)
            .as_ptr()
            .wrapping_add(span.len());
        // SAFETY: the static transition admits MAX bytes and every later write
        // starts strictly after this newly initialized, exclusively lent region.
        let bytes = unsafe {
            &mut *write::raw::fill::<LEFT, MAX, NEXT, _>((&mut span.len, pointer), source)
        };
        (
            Fill {
                target: self.target,
            },
            bytes,
        )
    }

    pub fn finish(self, source: Value<&[u8], LEFT>) {
        let _ = self.write::<LEFT, 0>(source);
    }
}

const _: () = assert!(size_of::<Fill<'_, 326>>() == size_of::<usize>());
