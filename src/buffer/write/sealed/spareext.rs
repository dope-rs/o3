use crate::buffer::{
    self,
    write::{self, SpareExt, edit},
};

impl<T: buffer::raw::Exclusive> SpareExt for T {
    fn spare(&mut self) -> write::raw::Spare<'_> {
        write::raw::spare(self.spare_parts())
    }

    fn try_prefix<const N: usize>(
        &mut self,
        offset: usize,
    ) -> Result<edit::Edit<'_, N>, edit::Error> {
        let used = *self.len_mut() as usize;
        if offset > used || N > used - offset {
            return Err(edit::Error::new(offset, N, used));
        }
        Ok(unsafe { self.edit(offset) })
    }
}
