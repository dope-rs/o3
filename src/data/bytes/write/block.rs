use crate::{data::bytes::write, proof::range, store};

#[derive(Clone, Copy, Debug)]
pub struct Block<'a, const N: usize>(pub &'a [u8; N], pub range::Fitted<usize, range::Degree<N>>);

impl<const N: usize> write::Phrase for Block<'_, N> {
    const TEXT: store::Sealed = store::Sealed(false);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.block(*self)
    }
}
