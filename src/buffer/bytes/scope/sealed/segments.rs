use crate::{
    alloc,
    buffer::{
        bytes::{bounded::Value, scope::Filled},
        write,
    },
};
use std::{mem, ops::Range, ptr::NonNull, slice};

pub trait Publish: write::Commit {
    fn publish<const N: usize, const S: usize>(
        filled: Filled<write::raw::Spare<'_, 0, Self>, N, S>,
    ) {
        Self::commit(filled.into_inner());
    }
}

impl Publish for u32 {}
impl Publish for Value<Vec<u8>> {}

pub struct Count(Range<u16>);

impl write::Commit for Count {
    fn commit(out: write::raw::Spare<'_, 0, Self>) {
        out.target.0.end += out.len as u16;
    }
}

impl Publish for Count {
    fn publish<const N: usize, const S: usize>(
        filled: Filled<write::raw::Spare<'_, 0, Self>, N, S>,
    ) {
        let (out, start) = filled.into_parts();
        out.target.0.start = out.target.0.end + start as u16;
        out.target.0.end += out.len as u16;
    }
}

pub struct Segments<'a> {
    bytes: &'a mut Vec<u8>,
    ranges: &'a mut Vec<Range<u16>>,
}

pub struct Segment<'a> {
    slot: alloc::raw::Vacant<'a, Range<u16>>,
    bytes: &'a mut Vec<u8>,
    count: Count,
    limit: u16,
}

#[derive(Debug)]
pub enum Reserve {
    Ranges(alloc::Error),
    Payload(alloc::Error),
}

impl<'a> Segments<'a> {
    pub fn new(bytes: &'a mut Vec<u8>, ranges: &'a mut Vec<Range<u16>>) -> Self {
        bytes.clear();
        ranges.clear();
        Self { bytes, ranges }
    }

    pub fn try_reserve(&mut self, limit: u16) -> Result<Segment<'_>, Reserve> {
        let slot = alloc::raw::Vacant::try_one::<false>(self.ranges).map_err(Reserve::Ranges)?;
        alloc::Global
            .try_grow(self.bytes, usize::from(limit))
            .map_err(Reserve::Payload)?;
        Ok(Segment {
            slot,
            bytes: self.bytes,
            count: Count(0..0),
            limit,
        })
    }
}

impl Segment<'_> {
    pub fn spare(&mut self) -> write::raw::Spare<'_, 0, Count> {
        let used = self.count.0.end;
        let spare = self.bytes.spare_capacity_mut();
        let suffix = unsafe { spare.get_unchecked_mut(usize::from(used)..) };
        write::raw::Spare {
            pointer: NonNull::from(suffix).cast(),
            target: &mut self.count,
            capacity: u32::from(self.limit - used),
            len: 0,
        }
    }

    pub fn commit(self) {
        let end = self.bytes.len() + usize::from(self.count.0.end);
        unsafe { self.bytes.set_len(end) };
        self.slot.insert(self.count.0);
    }
}

pub struct Iter<'a> {
    bytes: &'a mut [u8],
    ranges: slice::Iter<'a, Range<u16>>,
}

impl<'a> IntoIterator for Segments<'a> {
    type Item = &'a mut [u8];
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        Iter {
            bytes: self.bytes,
            ranges: self.ranges.iter(),
        }
    }
}

impl<'a> Iterator for Iter<'a> {
    type Item = &'a mut [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let range = self.ranges.next()?;
        let bytes = mem::take(&mut self.bytes);
        let (segment, rest) = unsafe { bytes.split_at_mut_unchecked(usize::from(range.end)) };
        self.bytes = rest;
        Some(unsafe { segment.get_unchecked_mut(usize::from(range.start)..) })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.ranges.size_hint()
    }
}

impl ExactSizeIterator for Iter<'_> {}
