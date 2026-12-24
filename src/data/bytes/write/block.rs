use crate::{data::bytes::write, proof::range, store};

/// the front of `N` bytes, which a pen may copy whole
#[derive(Clone, Copy, Debug)]
pub struct Block<'a, const N: usize>(pub &'a [u8; N], pub range::Fitted<usize, range::Degree<N>>);

impl<const N: usize> write::Phrase for Block<'_, N> {
    const TEXT: store::Utf8 = store::Utf8(false);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.block(*self)
    }
}
