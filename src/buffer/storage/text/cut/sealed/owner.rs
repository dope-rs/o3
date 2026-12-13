use std::{marker::PhantomData, num::NonZero};

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    buffer::{self, storage::text::cut::sealed::point::Point},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Boundary,
    Length,
    Index { value: usize },
    Allocation(alloc::Exhausted),
}

impl From<alloc::Exhausted> for Error {
    fn from(error: alloc::Exhausted) -> Self {
        Self::Allocation(error)
    }
}

impl From<alloc::Overflow> for Error {
    fn from(_: alloc::Overflow) -> Self {
        Self::Length
    }
}

pub(super) fn narrow(value: usize) -> Result<u32, Error> {
    u32::try_from(value).map_err(|_error| Error::Index { value })
}

#[derive(Clone, Copy, Debug)]
pub enum Edit {
    Keep,
    Insert,
    Wrap,
}

pub trait Lead {
    const TEXT: &'static str;
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Cuts {
    _thread: ThreadBound,
    first: Option<NonZero<u32>>,
    index: u32,
    pub(super) end: u32,
    pub(super) tail: u32,
}

impl Cuts {
    fn start<const D: usize>(self) -> usize {
        self.first.map_or(0, |n| n.get() as usize + D)
    }

    fn field(
        first: Option<NonZero<u32>>,
        start: usize,
        text: &str,
        index: usize,
    ) -> Result<Self, Error> {
        if !text.is_char_boundary(index) {
            return Err(Error::Boundary);
        }
        Ok(Self {
            _thread: ThreadBound::NEW,
            first,
            index: narrow(start + index)?,
            end: narrow(start + text.len())?,
            tail: 0,
        })
    }

    pub(super) unsafe fn finish<const D: usize, const SEP: u8>(
        self,
        mut bytes: Vec<u8>,
    ) -> Owner<D, SEP> {
        unsafe { bytes.set_len(bytes.capacity()) };
        Owner {
            value: unsafe { String::from_utf8_unchecked(bytes) }.into_boxed_str(),
            cuts: self,
        }
    }

    unsafe fn copy<const D: usize, const SEP: u8, const N: usize>(
        self,
        plan: array::Plan<u8, usize>,
        parts: [&[u8]; N],
    ) -> Result<Owner<D, SEP>, alloc::Exhausted> {
        let mut bytes = plan.try_vec()?;
        unsafe {
            buffer::raw::Transfer::copy_to(&parts, bytes.as_mut_ptr());
            Ok(self.finish(bytes))
        }
    }
}

#[derive(Debug)]
pub struct Owner<const D: usize, const SEP: u8> {
    value: Box<str>,
    pub(super) cuts: Cuts,
}

struct Layout<P> {
    lead: PhantomData<fn() -> P>,
    edit: Edit,
    cuts: Cuts,
    buffer: array::Plan<u8, usize>,
}

pub struct Plan<const D: usize, const SEP: u8, P> {
    text: String,
    layout: Layout<P>,
}

impl<P: Lead> Layout<P> {
    fn admit<const D: usize, const SEP: u8>(
        text: &str,
        [first, index, end, tail]: [usize; 4],
        edit: Edit,
    ) -> Result<Self, Error> {
        const { assert!(D <= u32::MAX as usize && SEP.is_ascii()) }
        let cuts = Cuts {
            _thread: ThreadBound::NEW,
            first: NonZero::new(narrow(first)?),
            index: narrow(index)?,
            end: narrow(end)?,
            tail: narrow(tail)?,
        };
        let start = cuts.start::<D>();
        let (prefix, body) = match edit {
            Edit::Wrap if P::TEXT.len() == start && end == start + text.len() => (P::TEXT, text),
            Edit::Wrap => return Err(Error::Boundary),
            _ => (text, text.get(start..).ok_or(Error::Boundary)?),
        };
        if !prefix.is_char_boundary(first)
            || !(start..=end).contains(&index)
            || !body.is_char_boundary(index - start)
        {
            return Err(Error::Boundary);
        }
        let rest = body.get(end - start..).ok_or(Error::Boundary)?;
        let extra = match edit {
            Edit::Keep => {
                if tail <= end
                    || rest.as_bytes().first() != Some(&SEP)
                    || !rest.is_char_boundary(tail - end)
                {
                    return Err(Error::Boundary);
                }
                0
            }
            _ if tail != end + 1 => return Err(Error::Boundary),
            Edit::Insert => 1,
            Edit::Wrap => start + 1,
        };
        Ok(Self {
            lead: PhantomData,
            edit,
            cuts,
            buffer: array::Plan::try_new(text.len() + extra)?,
        })
    }

    unsafe fn copy<const D: usize, const SEP: u8>(
        self,
        text: &str,
    ) -> Result<Owner<D, SEP>, alloc::Exhausted> {
        let text = text.as_bytes();
        unsafe {
            match self.edit {
                Edit::Keep => self.cuts.copy(self.buffer, [text]),
                Edit::Insert => {
                    let (head, rest) = text.split_at_unchecked(self.cuts.end as usize);
                    self.cuts.copy(self.buffer, [head, &[SEP], rest])
                }
                Edit::Wrap => self
                    .cuts
                    .copy(self.buffer, [P::TEXT.as_bytes(), text, &[SEP]]),
            }
        }
    }
}

impl<const D: usize, const SEP: u8, P: Lead> Plan<D, SEP, P> {
    pub fn try_new(text: String, ends: [usize; 4], edit: Edit) -> Result<Self, Error> {
        let layout = Layout::<P>::admit::<D, SEP>(&text, ends, edit)?;
        Ok(Self { text, layout })
    }

    pub fn span(&self) -> u32 {
        self.layout.cuts.tail - self.layout.cuts.end
    }

    pub fn try_build(self) -> Result<Owner<D, SEP>, alloc::Exhausted> {
        let Self { text, layout } = self;
        if text.capacity() != *layout.buffer.extent() {
            return unsafe { layout.copy(&text) };
        }
        let mut bytes = text.into_bytes();
        let end = layout.cuts.end as usize;
        unsafe {
            if !matches!(layout.edit, Edit::Keep) {
                let start = bytes.as_mut_ptr();
                let at = start.add(end);
                if let Edit::Wrap = layout.edit {
                    start.add(P::TEXT.len()).copy_from(start, bytes.len());
                    buffer::raw::Transfer::copy_to(P::TEXT.as_bytes(), start);
                } else {
                    at.add(1).copy_from(at, bytes.len() - end);
                }
                at.write(SEP);
            }
            Ok(layout.cuts.finish(bytes))
        }
    }

    pub fn try_copy(text: &str, ends: [usize; 4], edit: Edit) -> Result<Owner<D, SEP>, Error> {
        let layout = Layout::<P>::admit::<D, SEP>(text, ends, edit)?;
        Ok(unsafe { layout.copy(text) }?)
    }
}

impl<const D: usize, const SEP: u8> Owner<D, SEP> {
    pub fn try_clone(&self) -> Result<Self, alloc::Exhausted> {
        let bytes = self.value.as_bytes();
        unsafe { self.cuts.copy(array::Plan::from_slice(bytes), [bytes]) }
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn first(&self) -> Option<&str> {
        self.cuts
            .first
            .map(|end| unsafe { self.value.get_unchecked(..end.get() as usize) })
    }

    pub fn middle(&self) -> Point<'_> {
        let start = self.cuts.start::<D>();
        Point {
            text: unsafe { self.value.get_unchecked(start..self.cuts.end as usize) },
            index: self.cuts.index - start as u32,
        }
    }

    pub fn tail(&self) -> Point<'_> {
        Point {
            text: unsafe { self.value.get_unchecked(self.cuts.end as usize..) },
            index: self.cuts.tail - self.cuts.end,
        }
    }

    pub fn body(&self) -> &str {
        let range = self.cuts.end as usize + 1..self.cuts.tail as usize;
        unsafe { self.value.get_unchecked(range) }
    }

    pub fn try_new(field: &str, index: usize, tail: Point<'_>) -> Result<Self, Error> {
        let cuts = Cuts::field(None, 0, field, index)?;
        Self::join(cuts, ["", field], Self::separator(tail)?, tail)
    }

    pub fn try_middle(&self, field: &str, index: usize) -> Result<Self, Error> {
        let start = self.cuts.start::<D>();
        let cuts = Cuts::field(self.cuts.first, start, field, index)?;
        let lead = unsafe { self.value.get_unchecked(..start) };
        Self::join(cuts, [lead, field], &[], self.tail())
    }

    pub fn try_tail(&self, tail: Point<'_>) -> Result<Self, Error> {
        let head = unsafe { self.value.get_unchecked(..self.cuts.end as usize) };
        Self::join(self.cuts, [head, ""], Self::separator(tail)?, tail)
    }

    fn separator(tail: Point<'_>) -> Result<&[u8], Error> {
        const { assert!(SEP.is_ascii()) }
        if tail.index == 0 {
            Ok(&[SEP])
        } else if tail.text.as_bytes().first() == Some(&SEP) {
            Ok(&[])
        } else {
            Err(Error::Boundary)
        }
    }

    fn join(mut cuts: Cuts, head: [&str; 2], sep: &[u8], tail: Point<'_>) -> Result<Self, Error> {
        let start = cuts.end as usize + sep.len();
        let len = start.checked_add(tail.text.len()).ok_or(Error::Length)?;
        cuts.tail = narrow(start + tail.index as usize)?;
        let plan = array::Plan::try_new(len)?;
        let parts = [
            head[0].as_bytes(),
            head[1].as_bytes(),
            sep,
            tail.text.as_bytes(),
        ];
        Ok(unsafe { cuts.copy(plan, parts) }?)
    }

    pub fn try_suffix(&self, suffix: &str) -> Result<Self, Error> {
        let end = self.cuts.tail as usize;
        let plan = array::Plan::try_new(end + suffix.len())?;
        let head = unsafe { self.value.as_bytes().get_unchecked(..end) };
        Ok(unsafe { self.cuts.copy(plan, [head, suffix.as_bytes()]) }?)
    }
}

const _: () = assert!(size_of::<Owner<3, b'/'>>() == 4 * size_of::<usize>());
