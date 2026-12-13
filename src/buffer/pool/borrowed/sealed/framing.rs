use std::slice;

use crate::buffer::pool::borrowed;

/// The space preceding a payload in its exclusively borrowed slot.
pub struct Framing<'frame, 'pool> {
    pub(super) payload: &'frame mut borrowed::Slice<'pool>,
    pub(super) headroom: u32,
}

impl<'frame, 'pool> Framing<'frame, 'pool> {
    pub fn headroom_mut(&mut self) -> &mut [u8] {
        let len = self.headroom as usize;
        // SAFETY: these initialized bytes precede the payload in the same exclusively borrowed slot.
        unsafe { slice::from_raw_parts_mut(self.payload.data.sub(len), len) }
    }

    pub fn try_reserve(
        self,
        prefix: usize,
        suffix: usize,
    ) -> Result<Frame<'frame, 'pool>, borrowed::Error> {
        if prefix > self.headroom as usize {
            return Err(borrowed::Error::Prefix {
                requested: prefix,
                available: self.headroom,
            });
        }
        let spare = self.payload.span.capacity().get() - self.headroom - self.payload.span.len;
        if suffix > spare as usize {
            return Err(borrowed::Error::Suffix {
                requested: suffix,
                available: spare,
            });
        }
        Ok(Frame {
            payload: self.payload,
            prefix: prefix as u32,
            suffix: suffix as u32,
        })
    }
}

/// One admitted framing change borrowing its original exclusive slot.
pub struct Frame<'frame, 'pool> {
    payload: &'frame mut borrowed::Slice<'pool>,
    prefix: u32,
    suffix: u32,
}

impl<'frame> Frame<'frame, '_> {
    pub fn join(self) -> &'frame mut [u8] {
        self.payload.data = self.payload.data.wrapping_sub(self.prefix as usize);
        self.payload.span.len += self.prefix + self.suffix;
        self.payload.as_mut_slice()
    }
}

const _: () = assert!(size_of::<Frame<'static, 'static>>() == 2 * size_of::<usize>());
