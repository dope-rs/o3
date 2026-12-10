use crate::buffer::pool::borrowed;

/// One admitted framing change borrowing its original exclusive slot.
pub struct Frame<'frame, 'pool> {
    pub(in crate::buffer::pool) payload: &'frame mut borrowed::Slice<'pool>,
    pub(in crate::buffer::pool) prefix: u32,
    pub(in crate::buffer::pool) suffix: u32,
}

impl<'frame> Frame<'frame, '_> {
    pub fn len(&self) -> usize {
        self.payload_end() + self.suffix as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn payload_end(&self) -> usize {
        self.prefix as usize + self.payload.len()
    }

    pub fn join(self) -> &'frame mut [u8] {
        self.payload.data = self.payload.data.wrapping_sub(self.prefix as usize);
        self.payload.span.len += self.prefix + self.suffix;
        self.payload.as_mut_slice()
    }
}

const _: () = assert!(size_of::<Frame<'static, 'static>>() == 2 * size_of::<usize>());
