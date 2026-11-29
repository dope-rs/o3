use std::{num::NonZero, ops};

pub use error::Error;

use crate::buffer;

mod error;

/// One source and the proof admitted against that source.
#[must_use]
#[repr(C)]
#[derive(Debug)]
pub struct Input<S, P = ()> {
    pub(in crate::buffer) source: S,
    pub(in crate::buffer) proof: P,
}

#[derive(Debug)]
pub struct Prefix<const MAX: u32> {
    pub(in crate::buffer) start: u32,
    pub(in crate::buffer) end: NonZero<u32>,
}

impl<const MAX: u32> Prefix<MAX> {
    pub const fn count(&self) -> NonZero<u32> {
        self.end
    }
}

impl<'a, R> From<&'a mut R> for Input<&'a mut R> {
    fn from(source: &'a mut R) -> Self {
        Self { source, proof: () }
    }
}

impl<R: AsRef<[u8]>, P> Input<&mut R, P> {
    pub fn as_slice(&self) -> &[u8] {
        self.source.as_ref()
    }

    pub fn try_get(
        &self,
        range: ops::Range<usize>,
    ) -> Result<buffer::View<'_, R>, buffer::storage::range::Error> {
        buffer::View::new(&*self.source).try_get(range)
    }
}

impl<'a, R: buffer::raw::Source> Input<&'a mut R> {
    pub fn try_prefix<const MAX: u32>(
        self,
        start: usize,
        count: NonZero<usize>,
    ) -> Result<Input<&'a mut R, Prefix<MAX>>, Error> {
        if count.get() > MAX as usize {
            return Err(Error::Maximum {
                count,
                maximum: MAX,
            });
        }
        let bounds = start..count.get();
        let len = self.source.as_ref().len();
        if !buffer::is_within(&bounds, len) {
            return Err(Error::Range(buffer::storage::range::Error::new(
                bounds, len,
            )));
        }
        // SAFETY: the maximum and range checks admitted this unchanged source prefix.
        Ok(unsafe { self.prefix(start, count) })
    }
}

impl<R: buffer::raw::Source, const MAX: u32> Input<&mut R, Prefix<MAX>> {
    pub fn left(&self) -> usize {
        self.source.as_ref().len() - self.proof.end.get() as usize
    }

    pub fn view(&self) -> buffer::View<'_, R> {
        let bounds = ops::Range {
            start: self.proof.start as usize,
            end: self.proof.end.get() as usize,
        };
        // SAFETY: the input retains the original stable source and its admitted range.
        unsafe { buffer::raw::view(&*self.source, bounds) }
    }
}

impl<'a, R: buffer::raw::Consume, const MAX: u32> Input<&'a mut R, Prefix<MAX>> {
    pub fn commit(self) -> &'a mut R {
        let Self { source, proof } = self;
        R::consume(Input {
            source: &mut *source,
            proof,
        });
        source
    }
}

const _: () = {
    assert!(size_of::<Input<&'static mut buffer::storage::Shared>>() == size_of::<usize>());
    assert!(size_of::<Prefix<{ u32::MAX }>>() == 8);
    assert!(size_of::<Option<Prefix<{ u32::MAX }>>>() == 8);
};

impl<'a, 'd> Input<&'a mut buffer::resident::Shared<'d>> {
    pub fn project(
        self,
        index: usize,
        range: ops::Range<usize>,
    ) -> Option<Input<&'a mut buffer::resident::Shared<'d>, ops::Range<usize>>> {
        if index != 0 {
            return None;
        }
        let len = NonZero::new(self.source.len())?;
        if range.start > range.end || range.end > len.get() {
            return None;
        }
        Some(Input {
            source: self.source,
            proof: range,
        })
    }
}

impl<'d> Input<&mut buffer::resident::Shared<'d>, ops::Range<usize>> {
    pub fn len(&self) -> usize {
        self.proof.end - self.proof.start
    }

    pub fn try_project(
        self,
    ) -> Result<
        Option<buffer::storage::NonEmpty<buffer::resident::Shared<'d>>>,
        crate::mem::rc::Error,
    > {
        if self.proof.start == self.proof.end {
            return Ok(None);
        }
        let bytes = self.as_ref();
        // SAFETY: this private range was admitted against the unchanged original owner.
        let owner = unsafe { self.source.try_view(bytes) }?;
        // SAFETY: the admitted range is nonempty and retaining preserves its exact extent.
        Ok(Some(unsafe { buffer::storage::NonEmpty::assume(owner) }))
    }
}

impl AsRef<[u8]> for Input<&mut buffer::resident::Shared<'_>, ops::Range<usize>> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the exclusive source loan preserves the admitted range until consumption.
        unsafe { self.source.as_slice().get_unchecked(self.proof.clone()) }
    }
}

impl<'a> Input<&'a mut buffer::storage::Shared> {
    pub fn try_tail(
        self,
        start: usize,
    ) -> Result<Input<&'a mut buffer::storage::Shared, (usize, usize)>, buffer::write::consume::Error>
    {
        let len = self.source.len();
        buffer::write::consume::Error::check(start, len)?;
        Ok(Input {
            source: self.source,
            proof: (start, len - start),
        })
    }
}

impl Input<&mut buffer::storage::Shared, (usize, usize)> {
    pub fn len(&self) -> usize {
        self.proof.1
    }
}

impl buffer::Residency for Input<&mut buffer::storage::Shared, (usize, usize)> {
    fn resident(&self) -> usize {
        buffer::Residency::resident(&*self.source)
    }
}
