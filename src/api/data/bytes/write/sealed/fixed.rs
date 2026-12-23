use crate::{data::bytes::write, proof::range, store};

/// a text put together when compiled, read only from where it lives for ever
///
/// ```compile_fail,E0597
/// let text = o3::data::bytes::write::Fixed::<16>::new(b"now");
/// let _ = text.as_bytes();
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Fixed<const N: usize> {
    text: [u8; N],
    len: range::Fitted<usize, range::Degree<N>>,
}

impl<const N: usize> Fixed<N> {
    pub const BLANK: Self = {
        assert!(N.is_multiple_of(16));
        Self {
            text: [0; N],
            len: range::Fitted::ZERO,
        }
    };

    pub const fn new<const L: usize>(text: &[u8; L]) -> Self {
        const { assert!(L <= N, "a constant text is longer than its place") }
        Self::BLANK.and(text)
    }

    pub const fn and(mut self, text: &[u8]) -> Self {
        let end = self.len.admit(text.len());
        assert!(end.is_ok(), "a constant text is longer than its place");
        if let Ok(end) = end {
            let place = self.text.split_at_mut(self.len.get()).1;
            place.split_at_mut(text.len()).0.copy_from_slice(text);
            self.len = end;
        }
        self
    }

    pub const fn join<const M: usize>(self, other: &Fixed<M>) -> Self {
        self.and(other.text.split_at(other.len.get()).0)
    }

    pub const fn len(&self) -> usize {
        self.len.get()
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline(always)]
    pub const fn as_bytes(&'static self) -> &'static [u8] {
        self.text.split_at(self.len.get()).0
    }

    #[inline(always)]
    pub const fn prefix(&'static self, len: usize) -> write::Prefix<'static> {
        write::Prefix::cut(&self.text, self.len, len)
    }

    #[inline(always)]
    pub(in crate::data::bytes::write) const fn parts(&self) -> (&[[u8; 16]], usize) {
        (self.text.as_chunks().0, self.len.get())
    }
}

impl<const N: usize> write::Phrase for &'static Fixed<N> {
    const TEXT: store::Sealed = store::Sealed(false);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.fixed(self)
    }
}
