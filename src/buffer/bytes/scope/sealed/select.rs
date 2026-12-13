use crate::{
    base::{marker::ThreadBound, num::bounded},
    buffer::{self, bytes::scope::Window},
};
use std::{num::NonZero, ops::Range};

pub struct Fixed<P, const N: usize, const S: usize> {
    source: P,
    at: NonZero<usize>,
    thread: ThreadBound,
}

pub struct Selection<P> {
    source: P,
    at: NonZero<usize>,
    range: Range<usize>,
    thread: ThreadBound,
}

impl<P, const N: usize, const S: usize> Fixed<P, N, S> {
    pub fn into_inner(self) -> P {
        self.source
    }
}

impl<P: buffer::raw::Mutable, const N: usize, const S: usize> Fixed<P, N, S> {
    pub fn try_at(mut source: P, at: NonZero<usize>) -> Result<Self, P> {
        if Window::<N, S>::try_at(source.as_mut(), at).is_none() {
            return Err(source);
        }
        Ok(Self {
            source,
            at,
            thread: ThreadBound::NEW,
        })
    }

    pub fn window(&mut self) -> Window<'_, N, S> {
        Window::new(self.at, self.source.as_mut())
    }

    pub fn split<const MAX: u64>(self, position: bounded::U64<0, MAX>) -> Selection<P> {
        const { assert!((MAX as u128) < N as u128, "bounds") };
        let start = self.at.get() + position.get() as usize + 1;
        Selection {
            range: start..self.source.as_ref().len(),
            source: self.source,
            at: self.at,
            thread: self.thread,
        }
    }
}

impl<P> Selection<P> {
    pub fn into_inner(self) -> P {
        self.source
    }

    pub fn into_parts(self) -> (P, Range<usize>) {
        (self.source, self.range)
    }

    pub fn source(&self) -> &P {
        &self.source
    }

    pub fn start(&self) -> usize {
        self.range.start
    }

    pub fn try_trim(&mut self, len: usize) -> Result<(), usize> {
        let room = self.range.end - self.range.start;
        if len > room {
            return Err(room);
        }
        self.range.end = self.range.start + len;
        Ok(())
    }
}

impl<P: buffer::raw::Source> Selection<P> {
    pub fn try_range(source: P, range: Range<usize>) -> Result<Self, P> {
        if range.start == 0 || source.as_ref().get(range.clone()).is_none() {
            return Err(source);
        }
        Ok(Self {
            source,
            at: NonZero::<usize>::MIN,
            range,
            thread: ThreadBound::NEW,
        })
    }

    pub fn as_slice(&self) -> &[u8] {
        unsafe { self.source.as_ref().get_unchecked(self.range.clone()) }
    }

    pub fn prefix(&self) -> &[u8] {
        unsafe { self.source.as_ref().get_unchecked(1..self.at.get()) }
    }
}

impl<P: buffer::raw::Mutable> Selection<P> {
    pub fn parts(&mut self) -> (&[u8], &mut [u8]) {
        let bytes = self.source.as_mut();
        let (prefix, selected) = unsafe {
            bytes
                .get_unchecked_mut(..self.range.end)
                .split_at_mut_unchecked(self.range.start)
        };
        (prefix, selected)
    }
}

impl<P: buffer::raw::Freeze> Selection<P> {
    pub fn freeze(self) -> Selection<P::Output> {
        Selection {
            source: self.source.freeze(),
            at: self.at,
            range: self.range,
            thread: self.thread,
        }
    }
}
