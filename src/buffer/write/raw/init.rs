use crate::{
    alloc,
    buffer::{self, write, write::consume},
};

impl<W: super::Writer> write::Init for W {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        use buffer::raw::Length as _;

        let (len, mut out) = self.parts();
        let added = source.len();
        let out = consume::Error::take_mut(&mut out, added)?;
        unsafe { source.initialize(out) };
        *len = W::Len::from_usize(len.into_usize() + added);
        Ok(())
    }

    fn bounded<B: super::Bounded>(&mut self, source: B) -> Result<(), Self::Error> {
        use buffer::raw::Length as _;
        let (len, spare) = self.parts();
        consume::Error::check(source.limit(), spare.len())?;
        // SAFETY: the writer admitted the source's limit in its disjoint suffix.
        let added = unsafe { super::Cursor::write_bound(&source, spare) };
        *len = W::Len::from_usize(len.into_usize() + added);
        Ok(())
    }
}

impl write::Init for Vec<u8> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        let added = source.len();
        alloc::VecExt::try_reserve(self, added)?;
        // SAFETY: reservation retains the initializer's exact exclusive suffix.
        unsafe { source.initialize(self.spare_capacity_mut().get_unchecked_mut(..added)) };
        // SAFETY: the initializer wrote the complete admitted suffix.
        unsafe { write::raw::publish_suffix(self, added) };
        Ok(())
    }
}

impl write::Init for write::Append<'_> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        self.out.try_init(source)
    }
}
