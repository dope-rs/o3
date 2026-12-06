use crate::{
    alloc,
    buffer::{self, write, write::consume},
};

unsafe fn append<T: buffer::raw::Transfer + ?Sized>(
    out: &mut Vec<u8>,
    source: &T,
    len: usize,
) -> Result<(), alloc::Error> {
    alloc::VecExt::try_reserve(out, len)?;
    // SAFETY: len is the complete source extent and admission retained its disjoint suffix.
    unsafe {
        source.copy_to(out.spare_capacity_mut().as_mut_ptr().cast());
        write::raw::publish_suffix(out, len);
    }
    Ok(())
}

impl write::Sink for Vec<u8> {
    type Error = alloc::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        // SAFETY: the immutable slice supplies its own extent.
        unsafe { append(self, bytes, bytes.len()) }
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        let len = slices
            .iter()
            .try_fold(0usize, |len, slice| len.checked_add(slice.len()))
            .ok_or(alloc::Error::Overflow)?;
        // SAFETY: this checked sum belongs to exactly these unchanged slices.
        unsafe { append(self, &slices, len) }
    }
}

impl<W: write::raw::Writer> write::Sink for W {
    type Error = consume::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let (len, out) = self.parts();
        consume::Error::check(bytes.len(), out.len())?;
        // SAFETY: the single slice fits the owner's disjoint unpublished bytes.
        unsafe { write::raw::copy((len, out), bytes, bytes.len()) };
        Ok(())
    }

    fn write_pair(&mut self, first: &[u8], second: &[u8]) -> Result<(), Self::Error> {
        let parts = self.parts();
        let total = first.len() + second.len();
        if total > parts.1.len() {
            self.write_slice(first)?;
            return self.write_slice(second);
        }
        // SAFETY: both lengths fit isize, and their sum fits the checked disjoint suffix.
        unsafe { write::raw::copy(parts, &[first, second], total) };
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        // SAFETY: Writer retains the original count and disjoint suffix.
        unsafe { write::raw::try_append(self.parts(), slices) }
    }
}
