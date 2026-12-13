use crate::{
    alloc::array,
    buffer::{
        self,
        storage::text::cut::sealed::owner::{self, Cuts, Error, Owner},
    },
};

pub struct Fill<const D: usize, const SEP: u8> {
    bytes: Vec<u8>,
    cuts: Cuts,
    cursor: usize,
}

impl<const D: usize, const SEP: u8> Fill<D, SEP> {
    pub fn try_new(owner: &Owner<D, SEP>, len: usize, suffix: &str) -> Result<Self, Error> {
        if len == 0 {
            return Err(Error::Length);
        }
        let mut cuts = owner.cuts;
        let head = cuts.end as usize;
        let cursor = head.checked_add(len).ok_or(Error::Length)?;
        let total = cursor.checked_add(suffix.len()).ok_or(Error::Length)?;
        let mut bytes = array::Plan::try_new(total)?.try_vec()?;
        owner::narrow(len)?;
        cuts.tail = owner::narrow(cursor)?;
        unsafe {
            let target = bytes.as_mut_ptr();
            buffer::raw::Transfer::copy_to(owner.as_str().as_bytes().get_unchecked(..head), target);
            buffer::raw::Transfer::copy_to(suffix.as_bytes(), target.add(cursor));
        }
        Ok(Self {
            bytes,
            cuts,
            cursor,
        })
    }

    pub fn try_push(&mut self, part: &str) -> Result<(), Error> {
        if part.len() >= self.cursor - self.cuts.end as usize {
            return Err(Error::Length);
        }
        self.cursor -= part.len() + 1;
        unsafe {
            let start = self.bytes.as_mut_ptr().add(self.cursor);
            start.write(SEP);
            buffer::raw::Transfer::copy_to(part.as_bytes(), start.add(1));
        }
        Ok(())
    }

    pub fn try_finish(self) -> Result<Owner<D, SEP>, Error> {
        if self.cursor != self.cuts.end as usize {
            return Err(Error::Length);
        }
        Ok(unsafe { self.cuts.finish(self.bytes) })
    }
}
