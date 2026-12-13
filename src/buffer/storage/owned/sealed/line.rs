use std::{borrow::Borrow, num::NonZero, ops};

use crate::{
    base::num::bounded,
    buffer::{
        self,
        bytes::window::Snapshot,
        storage::{self, range},
        write::Sink,
    },
    mem::Rejected,
};

#[derive(Clone, Copy)]
pub struct Columns<T, const MAX: u32> {
    first: bounded::raw::NonZeroU32<1, MAX>,
    stop: u32,
    mark: Option<NonZero<u32>>,
    data: T,
}

impl<T, const MAX: u32> Columns<T, MAX> {
    pub const fn first(&self) -> bounded::raw::NonZeroU32<1, MAX> {
        self.first
    }

    pub const fn stop(&self) -> u32 {
        self.stop
    }

    pub const fn mark(&self) -> Option<NonZero<u32>> {
        self.mark
    }
}

impl<T, const MAX: u32> ops::Deref for Columns<T, MAX> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.data
    }
}

#[derive(Copy)]
pub struct Line<S, P> {
    source: S,
    columns: P,
}

impl<S: Copy, P: Copy> Clone for Line<S, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, P> Line<S, P> {
    pub const fn source(&self) -> &S {
        &self.source
    }

    pub fn into_source(self) -> S {
        self.source
    }

    pub const fn columns(&self) -> &P {
        &self.columns
    }
}

impl<S: buffer::raw::Source, T, const MAX: u32> Line<S, Columns<T, MAX>> {
    pub fn try_new(
        source: S,
        first: bounded::raw::NonZeroU32<1, MAX>,
        stop: u32,
        mark: Option<NonZero<u32>>,
        data: T,
    ) -> Result<Self, Rejected<S, range::Error>> {
        let start = first.into_usize();
        let end = stop as usize;
        if let Err(error) = range::Error::check(&(start..end), source.as_ref().len()) {
            return Err(Rejected::new(source, error));
        }
        if let Some(mark) = mark
            && let Err(error) = range::Error::check(&(start..mark.get() as usize), end)
        {
            return Err(Rejected::new(source, error));
        }
        Ok(Self {
            source,
            columns: Columns {
                first,
                stop,
                mark,
                data,
            },
        })
    }
}

impl<S: buffer::raw::Source, P> Line<S, P> {
    pub fn borrow<T, const MAX: u32>(&self) -> Line<&[u8], &Columns<T, MAX>>
    where
        P: Borrow<Columns<T, MAX>>,
    {
        Line {
            source: self.source.as_ref(),
            columns: self.columns.borrow(),
        }
    }
}

impl<'a, T, const MAX: u32> Line<&'a [u8], &Columns<T, MAX>> {
    pub fn pair(&self) -> (&'a [u8], &'a [u8]) {
        let start = self.columns.first.into_usize();
        let end = self.columns.stop as usize;
        unsafe {
            (
                self.source.get_unchecked(..start - 1),
                self.source.get_unchecked(start..end),
            )
        }
    }

    pub fn marked(&self) -> Option<(&'a [u8], usize)> {
        let start = self.columns.mark?.get() as usize;
        let end = self.columns.stop as usize;
        Some((unsafe { self.source.get_unchecked(start..end) }, start))
    }

    pub fn try_snapshot<const N: usize>(
        &self,
        capacity: NonZero<usize>,
    ) -> Result<Line<Snapshot<N>, Columns<T, MAX>>, storage::AllocError>
    where
        T: Copy,
    {
        Ok(Line {
            source: Snapshot::try_copy(self.source, capacity)?,
            columns: *self.columns,
        })
    }
}

impl<P, const N: usize> Sink for Line<Snapshot<N>, P> {
    type Error = storage::AllocError;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.source.write_slice(bytes)
    }

    fn write_slices<const M: usize>(&mut self, slices: [&[u8]; M]) -> Result<(), Self::Error> {
        self.source.write_slices(slices)
    }
}
