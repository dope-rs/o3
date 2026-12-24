use crate::{data::bytes::write::sealed::pens::ink, proof::outcome};

/// bytes that are written from their front; who lent them takes `count` of them back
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
    /// the end of who lent it
    lent: Option<&'a mut u32>,
}

impl<'a> Window<'a> {
    pub const fn new(bytes: &'a mut [u8]) -> Self {
        Self {
            size: bytes.len(),
            rest: bytes,
            lent: None,
        }
    }

    /// on `bytes` that lie behind `end`, which `keep` moves over what is written
    ///
    /// ```
    /// use o3::data::bytes::write::{Scribe as _, Window};
    ///
    /// let (mut bytes, mut end) = ([0; 8], 0);
    /// for (word, is_kept) in [("one", true), ("two", false), ("six", true)] {
    ///     let mut out = Window::over(&mut bytes[end as usize..], &mut end);
    ///     out.put(word).expect("room");
    ///     if is_kept {
    ///         out.keep();
    ///     }
    /// }
    /// assert_eq!(bytes[..end as usize], *b"onesix");
    /// ```
    pub const fn over(bytes: &'a mut [u8], end: &'a mut u32) -> Self {
        Self {
            size: bytes.len(),
            rest: bytes,
            lent: Some(end),
        }
    }

    pub const fn count(&self) -> usize {
        self.size - self.rest.len()
    }

    pub const fn spare(&self) -> usize {
        self.rest.len()
    }

    /// what is written counts where the window was lent; one that is dropped leaves nothing there
    pub const fn keep(self) {
        let count = self.count() as u32;
        if let Some(end) = self.lent {
            *end = end.wrapping_add(count);
        }
    }

    /// a window of its own on what is not written yet: its bytes count when `room` takes them
    pub const fn trial(&mut self) -> Window<'_> {
        Window::new(self.rest)
    }

    /// the next `count` bytes, for a writer that takes a slice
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
        self.rest = unsafe { rest.get_unchecked_mut(wrote.count(rest)..) };
    }

    /// the next `K` bytes, for what is known only when more is written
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
