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
    ) -> Result<borrowed::Frame<'frame, 'pool>, borrowed::Error> {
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
        Ok(borrowed::Frame {
            payload: self.payload,
            prefix: prefix as u32,
            suffix: suffix as u32,
        })
    }
}
