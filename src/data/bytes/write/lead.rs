use crate::{data::bytes::write, store};

/// what stands in front of an item of a list, in one block; `own` is where the item's own opening begins
#[derive(Clone, Copy, Debug)]
pub struct Lead<const N: usize> {
    pub text: write::Fixed<N>,
    /// told only if a pen that looks for what it has said before is to take that opening by itself
    pub own: Option<usize>,
}

impl<const N: usize> write::Phrase for &'static Lead<N> {
    const TEXT: store::Sealed = store::Sealed(false);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.lead(self)
    }
}
