use crate::{
    alloc,
    buffer::{self, write},
};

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
