pub(super) mod owners;

use crate::{
    buffer::{segments::ranges::Owned, storage::range},
    mem::rc,
};
use std::{num::NonZero, ops};

pub(in crate::buffer::segments) struct Clip<'a, 'd> {
    owner: &'a Owned<'d>,
    index: u32,
    start: u32,
    end: u32,
}

impl<'a, 'd> Clip<'a, 'd> {
    pub(in crate::buffer::segments) fn new(
        owner: &'a Owned<'d>,
        index: usize,
    ) -> Result<Self, usize> {
        let count = owner.count().get() as usize;
        if index >= count {
            return Err(index - count);
        }
        let index = owner.first + index as u32;
        let (start, end) = unsafe { owner.span(index) };
        Ok(Self {
            owner,
            index,
            start,
            end,
        })
    }

    pub(in crate::buffer::segments) fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    pub(in crate::buffer::segments) fn project(
        &mut self,
        range: ops::Range<usize>,
    ) -> Result<(), range::Error> {
        range::Error::check(&range, self.len())?;
        self.end = self.start + range.end as u32;
        self.start += range.start as u32;
        Ok(())
    }

    pub(in crate::buffer::segments) fn try_project(self) -> Result<Option<Owned<'d>>, rc::Error> {
        let Some(len) = NonZero::new(self.len()) else {
            return Ok(None);
        };
        Ok(Some(Owned {
            owner: self.owner.owner.try_clone()?,
            first: self.index,
            end: self.index + 1,
            start: self.start,
            finish: self.end,
            len,
        }))
    }
}

impl AsRef<[u8]> for Clip<'_, '_> {
    fn as_ref(&self) -> &[u8] {
        unsafe { self.owner.bytes(self.start, self.end) }
    }
}
