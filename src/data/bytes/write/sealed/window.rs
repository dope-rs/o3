use crate::{data::bytes::write::sealed::pens::ink, proof::outcome};

/// Bytes that are written from their front; who lent them takes `count` of them back.
///
/// ```
/// use o3::data::bytes::write::{Scribe as _, Window};
///
/// let mut bytes = [0; 16];
/// let mut out = Window::new(&mut bytes);
/// let size = out.hold().expect("one byte");
/// out.put(("GET ", "key")).expect("seven");
/// *size = [out.count() as u8 - 1];
/// let count = out.count();
/// assert_eq!(bytes[..count], *b"\x07GET key");
/// ```
#[must_use]
#[derive(Debug)]
pub struct Window<'a> {
    pub(super) rest: &'a mut [u8],
    size: usize,
}

impl<'a> Window<'a> {
    pub const fn new(bytes: &'a mut [u8]) -> Self {
        Self {
            size: bytes.len(),
            rest: bytes,
        }
    }

    pub const fn count(&self) -> usize {
        self.size - self.rest.len()
    }

    pub const fn spare(&self) -> usize {
        self.rest.len()
    }

    /// A window of its own on what is not written yet: its bytes count when `room` takes them.
    pub const fn trial(&mut self) -> Window<'_> {
        Window::new(self.rest)
    }

    /// The next `count` bytes, for a writer that takes a slice.
    pub fn room(&mut self, count: usize) -> Result<&'a mut [u8], outcome::Dearth<usize, usize>> {
        let spare = self.spare();
        let place = self.rest.split_off_mut(..count);
        place.ok_or(outcome::Dearth { need: count, spare })
    }

    #[inline(always)]
    pub(super) fn pass(&mut self, wrote: ink::Wrote) {
        use std::mem::take;
        let rest = take(&mut self.rest);
        // SAFETY: an ink wrote so many bytes into this rest
        self.rest = unsafe { rest.get_unchecked_mut(wrote.count()..) };
    }

    /// The next `K` bytes, for what is known only when more is written.
    pub fn hold<const K: usize>(
        &mut self,
    ) -> Result<&'a mut [u8; K], outcome::Dearth<usize, usize>> {
        let spare = self.spare();
        let place = self.rest.split_off_mut(..K);
        place
            .and_then(<[u8]>::first_chunk_mut)
            .ok_or(outcome::Dearth { need: K, spare })
    }
}
