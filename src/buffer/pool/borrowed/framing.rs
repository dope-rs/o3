use crate::buffer::pool::{self, borrowed};

/// The space preceding a payload in its exclusively borrowed slot.
pub struct Framing<'frame, 'pool> {
    pub(in crate::buffer::pool) payload: &'frame mut borrowed::Slice<'pool>,
    pub(in crate::buffer::pool) headroom: u32,
}

impl<'frame, 'pool> Framing<'frame, 'pool> {
    pub fn headroom_mut(&mut self) -> &mut [u8] {
        pool::raw::headroom(self)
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
