use crate::{
    alloc,
    buffer::{self, write, write::consume},
};

impl write::Sink for Vec<u8> {
    type Error = alloc::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        write::Suffix::try_reserve(self, bytes)?.commit();
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        use buffer::raw::Transfer as _;

        let len = slices
            .iter()
            .try_fold(0usize, |len, slice| len.checked_add(slice.len()))
            .ok_or(alloc::Error::Overflow)?;
        alloc::Global.try_reserve(self, len)?;
        // SAFETY: len is the complete source extent and admission retained its disjoint suffix.
        unsafe { slices.copy_to(self.spare_capacity_mut().as_mut_ptr().cast()) };
        super::Filled(self, len).publish();
        Ok(())
    }
}

impl<W: write::Destination> write::Sink for W {
    type Error = consume::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let (len, out) = write::raw::Writer::parts(self.writer());
        consume::Error::check(bytes.len(), out.len())?;
        unsafe { super::copy((len, out), bytes, bytes.len()) };
        Ok(())
    }

    fn write_pair(&mut self, first: &[u8], second: &[u8]) -> Result<(), Self::Error> {
        let (len, out) = write::raw::Writer::parts(self.writer());
        let room = out.len();
        let total = first.len() + second.len();
        if total > room {
            consume::Error::check(first.len(), room)?;
            unsafe { super::copy((len, out), first, first.len()) };
            return Err(consume::Error::short(second.len(), room - first.len()));
        }
        // SAFETY: both lengths fit isize, and their sum fits the checked disjoint suffix.
        unsafe { super::copy((len, out), &[first, second], total) };
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        // SAFETY: Writer retains the original count and disjoint suffix.
        unsafe { super::try_append(write::raw::Writer::parts(self.writer()), slices) }
    }
}
