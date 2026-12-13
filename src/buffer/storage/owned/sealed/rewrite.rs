use std::{num::NonZero, ops::Range, ptr};

use crate::{
    alloc,
    buffer::{
        self,
        storage::Owned,
        write::{self, consume},
    },
    mem::Rejected,
};

/// Builds a suffix backwards. Prefix edits survive abandonment at the original length.
pub struct Rewrite<'a> {
    owner: &'a mut Owned,
    end: u32,
    back: u32,
}

impl<'a> Rewrite<'a> {
    pub fn try_new(owner: &'a mut Owned, end: NonZero<u32>) -> Result<Self, alloc::Exhausted> {
        owner.try_reserve(end)?;
        let end = end.get();
        Ok(Self {
            owner,
            end,
            back: end,
        })
    }

    pub fn prefix(&mut self) -> &mut [u8] {
        self.owner.as_mut()
    }

    fn try_start(&self, n: usize) -> Result<u32, consume::Error> {
        consume::Error::check(n, self.back as usize)?;
        Ok(self.back - n as u32)
    }

    pub fn try_prepend(&mut self, bytes: &[u8]) -> Result<(), consume::Error> {
        use buffer::raw::Transfer as _;

        let start = self.try_start(bytes.len())?;
        // SAFETY: the disjoint source fits the reserved range ending at back.
        unsafe { bytes.copy_to(self.owner.as_mut_ptr().add(start as usize)) };
        self.back = start;
        Ok(())
    }

    /// Copies a range of the current prefix, allowing overlap with its destination.
    pub fn try_move(&mut self, source: Range<usize>) -> Result<(), consume::Error> {
        consume::Error::check(source.start, source.end)?;
        consume::Error::check(source.end, self.owner.len())?;
        let n = source.end - source.start;
        let start = self.try_start(n)?;
        if source.start != start as usize {
            let base = self.owner.as_mut_ptr();
            // SAFETY: the prefix contains the source, the reserve covers the destination,
            // and both ranges belong to this exclusive allocation. Copy permits overlap.
            unsafe { ptr::copy(base.add(source.start), base.add(start as usize), n) };
        }
        self.back = start;
        Ok(())
    }

    fn try_cover(&self) -> Result<(), consume::Error> {
        consume::Error::check(self.back as usize, self.owner.len())
    }

    /// Keeps bytes already initialized in the prefix immediately before the suffix.
    pub fn try_keep(&mut self, n: usize) -> Result<(), consume::Error> {
        if n != 0 {
            let start = self.try_start(n)?;
            self.try_cover()?;
            self.back = start;
        }
        Ok(())
    }

    /// Publishes only when the prefix and suffix cover the requested extent.
    pub fn try_commit(self) -> Result<(), consume::Error> {
        self.try_cover()?;
        self.owner.len = self.end;
        Ok(())
    }
}

type Source<'a, P> = (Owned<P>, &'a [u8]);

#[must_use]
pub struct Suffix<'a, P: buffer::raw::Policy> {
    owner: Owned<P>,
    bytes: &'a [u8],
}

impl<'a, P: buffer::raw::Policy> Suffix<'a, P> {
    pub fn try_new(
        owner: Owned<P>,
        bytes: &'a [u8],
    ) -> Result<Self, Rejected<Source<'a, P>, consume::Error>> {
        if let Err(error) = consume::Error::check(bytes.len(), owner.capacity() - owner.len()) {
            return Err(Rejected::new((owner, bytes), error));
        }
        Ok(Self { owner, bytes })
    }

    pub fn cancel(self) -> Source<'a, P> {
        (self.owner, self.bytes)
    }

    pub fn commit<const TRIM: usize>(self) -> Owned<P> {
        let (mut owner, bytes) = self.cancel();
        let start = owner.len();
        if let Some((part, _)) = bytes.split_last_chunk::<TRIM>() {
            unsafe {
                let out = owner.as_mut_ptr().add(start);
                write::raw::publish((&mut owner.len, out), part, start + part.len());
            }
        } else {
            owner.len = (start + bytes.len()).saturating_sub(TRIM) as u32;
        }
        owner
    }
}

#[must_use]
pub struct Padded<'a, const HEAD: usize, const BODY: usize, const TAIL: usize> {
    owner: &'a mut Owned,
    start: usize,
    end: usize,
    growth: usize,
}

impl<'a, const HEAD: usize, const BODY: usize, const TAIL: usize> Padded<'a, HEAD, BODY, TAIL> {
    const WIDTH: usize = HEAD + BODY + TAIL;

    pub fn try_new(owner: &'a mut Owned, start: u32, width: u32) -> Result<Self, consume::Error> {
        let start = start as usize;
        let end = start + width as usize;
        consume::Error::check(end, owner.len())?;
        let growth = Self::WIDTH.saturating_sub(width as usize);
        if growth != 0 {
            consume::Error::check(growth, owner.capacity() - owner.len())?;
        }
        Ok(Self {
            owner,
            start,
            end,
            growth,
        })
    }

    pub fn commit(self, head: &[u8; HEAD], body: &[u8; BODY], fill: u8, tail: &[u8; TAIL]) -> u32 {
        use buffer::raw::Transfer as _;

        let Self {
            owner,
            start,
            end,
            growth,
        } = self;
        let stop = end + growth;
        let base = owner.as_mut_ptr();
        unsafe {
            if growth != 0 {
                ptr::copy(base.add(end), base.add(stop), owner.len() - end);
            }
            head.copy_to(base.add(start));
            body.copy_to(base.add(start + HEAD));
            base.add(start + HEAD + BODY)
                .write_bytes(fill, stop - start - Self::WIDTH);
            tail.copy_to(base.add(stop - TAIL));
        }
        if growth != 0 {
            owner.len += growth as u32;
        }
        growth as u32
    }
}
