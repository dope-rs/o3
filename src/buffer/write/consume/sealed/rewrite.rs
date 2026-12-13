use std::{io, num::NonZero};

use crate::buffer::{self, storage::sealed::compact, write::consume};

#[must_use]
pub struct Rewrite<'a, S> {
    source: &'a mut S,
    read: usize,
    written: usize,
}

impl<'a, S: buffer::raw::Mutable + buffer::raw::Store> Rewrite<'a, S> {
    pub fn new(source: &'a mut S) -> Self {
        Self {
            source,
            read: 0,
            written: 0,
        }
    }

    pub fn has_input(&self) -> bool {
        self.read != self.source.as_ref().len()
    }

    fn spare(&mut self) -> &mut [u8] {
        unsafe {
            self.source
                .as_mut()
                .get_unchecked_mut(self.written..self.read)
        }
    }

    pub fn try_fill(&mut self, count: usize, reader: &mut impl io::Read) -> Option<io::Result<()>> {
        let target = self.spare().get_mut(..count)?;
        let result = reader.read_exact(target);
        if result.is_ok() {
            self.written += count;
        }
        Some(result)
    }

    pub fn try_append(&mut self, bytes: &[u8]) -> Result<(), consume::Error> {
        consume::Error::take_mut(&mut self.spare(), bytes.len())?.copy_from_slice(bytes);
        self.written += bytes.len();
        Ok(())
    }

    pub fn prefix(
        &mut self,
        limit: usize,
    ) -> Option<buffer::raw::Input<&mut Self, NonZero<usize>>> {
        let proof = NonZero::new(self.written.min(limit))?;
        Some(unsafe { buffer::raw::Input::from_parts(self, proof) })
    }

    pub fn discard(prefix: buffer::raw::Input<&mut Self, NonZero<usize>>) {
        let (owner, count) = prefix.into_parts();
        let base = owner.source.as_mut().as_mut_ptr();
        owner.written -= count.get();
        unsafe { compact(base, count.get(), owner.written) };
    }

    pub fn commit(self) {
        S::restrict(unsafe { buffer::raw::Input::from_parts(self.source, 0..self.written) });
    }
}

impl<S: buffer::raw::Mutable> io::Read for Rewrite<'_, S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let bytes = self.source.as_ref();
        let mut tail = unsafe { bytes.get_unchecked(self.read..) };
        let count = tail.read(out)?;
        self.read += count;
        Ok(count)
    }
}

impl<S: buffer::raw::Mutable> AsRef<[u8]>
    for buffer::raw::Input<&mut Rewrite<'_, S>, NonZero<usize>>
{
    fn as_ref(&self) -> &[u8] {
        let (owner, count) = self.as_parts();
        unsafe { owner.source.as_ref().get_unchecked(..count.get()) }
    }
}
