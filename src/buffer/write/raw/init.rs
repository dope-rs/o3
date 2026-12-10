use crate::{
    alloc,
    buffer::{self, write, write::consume},
};

impl<W: super::Writer> write::Init for W {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        use buffer::raw::Length as _;

        let (len, out) = self.parts();
        let added = source.len();
        consume::Error::check(added, out.len())?;
        // SAFETY: this writer owns the admitted, disjoint suffix and its initialized count.
        unsafe { source.initialize(out.get_unchecked_mut(..added)) };
        *len = W::Len::from_usize(len.into_usize() + added);
        Ok(())
    }

    fn bounded<B: super::Bounded>(&mut self, source: B) -> Result<(), Self::Error> {
        use buffer::raw::Length as _;
        let (len, spare) = self.parts();
        consume::Error::check(source.limit(), spare.len())?;
        // SAFETY: the writer admitted the source's limit in its disjoint suffix.
        let added = unsafe { source.write_bound(spare) };
        *len = W::Len::from_usize(len.into_usize() + added);
        Ok(())
    }
}

impl write::Init for write::Append<'_> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        let added = source.len();
        alloc::VecExt::try_reserve(self.out, added)?;
        // SAFETY: reservation retains the initializer's exact exclusive suffix.
        unsafe { source.initialize(self.out.spare_capacity_mut().get_unchecked_mut(..added)) };
        // SAFETY: the initializer wrote the complete admitted suffix.
        unsafe { write::raw::publish_suffix(self.out, added) };
        Ok(())
    }
}
