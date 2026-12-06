use crate::buffer::pool::borrowed;

/// One admitted framing change borrowing its original exclusive slot.
pub struct Frame<'frame, 'pool> {
    pub(in crate::buffer::pool::borrowed) payload: &'frame mut borrowed::Slice<'pool>,
    pub(in crate::buffer::pool::borrowed) prefix: u32,
    pub(in crate::buffer::pool::borrowed) suffix: u32,
}

impl Frame<'_, '_> {
    pub fn len(&self) -> usize {
        self.payload_end() + self.suffix as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn payload_end(&self) -> usize {
        self.prefix as usize + self.payload.len()
    }

    pub fn join(self) {
        // SAFETY: try_frame admitted this prefix before the same live payload.
        self.payload.data = unsafe { self.payload.data.sub(self.prefix as usize) };
        self.payload.span.len += self.prefix + self.suffix;
    }
}

const _: () = assert!(size_of::<Frame<'static, 'static>>() == 2 * size_of::<usize>());
