use crate::{data::bytes::write, proof::range, store};

/// the front of some bytes, which a pen may copy in blocks of sixteen
#[derive(Clone, Copy, Debug)]
pub struct Prefix<'a> {
    source: &'a [u8],
    len: usize,
}

impl<'a> Prefix<'a> {
    #[inline(always)]
    pub const fn new(source: &'a [u8], len: usize) -> Self {
        let most = source.len();
        let len = if len < most { len } else { most };
        Self { source, len }
    }

    #[inline(always)]
    pub(super) const fn cut<const N: usize>(
        source: &'a [u8; N],
        end: range::Fitted<usize, range::Degree<N>>,
        len: usize,
    ) -> Self {
        let most = end.get();
        let len = if len < most { len } else { most };
        Self { source, len }
    }

    #[inline(always)]
    pub(crate) const fn as_bytes(&self) -> &'a [u8] {
        // SAFETY: `new`, `cut` and `from` end the length inside the source
        unsafe { self.source.split_at_unchecked(self.len).0 }
    }

    #[inline(always)]
    pub(in crate::data::bytes::write) const fn parts(self) -> (&'a [u8], usize) {
        (self.source, self.len)
    }
}

impl<'a, const N: usize> From<write::Block<'a, N>> for Prefix<'a> {
    #[inline(always)]
    fn from(write::Block(source, len): write::Block<'a, N>) -> Self {
        let len = len.get();
        Self { source, len }
    }
}

impl write::Phrase for Prefix<'_> {
    const TEXT: store::Utf8 = store::Utf8(false);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.prefix(*self)
    }
}
