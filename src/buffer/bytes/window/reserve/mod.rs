//! Rings that retain physical space for one fixed-size terminal write.
//! Ring allocation operations.

use std::{marker, mem, num};

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    buffer::{
        storage::inline,
        write::{self, consume},
    },
    depot::queue::ring,
};

pub use append::Append;
pub use error::Error;
pub use plan::Plan;
pub use prefix::Prefix;

mod append;
mod error;
mod plan;
mod prefix;
mod sealed;

/// An owned ring whose open state always retains its terminal reservation.
pub struct Ring<const N: usize> {
    buf: array::raw::Block<mem::MaybeUninit<u8>, num::NonZero<usize>>,
    thread: marker::PhantomData<ThreadBound>,
    state: ring::raw::State<usize>,
    closed: bool,
    deferred: u32,
}

impl<const N: usize> Ring<N> {
    pub fn try_new(plan: Plan<N>) -> Result<Self, alloc::Exhausted> {
        Ok(Self {
            buf: plan.capacity.try_allocate(())?,
            thread: marker::PhantomData,
            state: ring::raw::State::EMPTY,
            closed: false,
            deferred: 0,
        })
    }

    pub fn capacity(&self) -> usize {
        self.buf.len() - N
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.state.len()
    }

    pub fn as_slices(&self) -> (&[u8], &[u8]) {
        sealed::prefix(self, self.state.len())
    }

    fn limit(&self) -> usize {
        self.buf.len() - if self.closed { 0 } else { N }
    }

    fn vacant<const H: usize>(&self, withheld: usize) -> Option<usize> {
        (self.limit() - self.len())
            .checked_sub(withheld)?
            .checked_sub(H)
    }

    pub fn try_pair<'src, const H: usize>(
        &mut self,
        withheld: usize,
        slices: [&'src [u8]; 2],
    ) -> Option<Pair<'_, 'src, N, H>> {
        let room = self.vacant::<H>(withheld)?;
        Pair::try_new(self, room, Source { slices, cursor: [] })
    }

    pub fn try_inline<'src, const H: usize, const B: usize>(
        &mut self,
        withheld: usize,
        source: &'src mut inline::Prefix<B, 1>,
    ) -> Option<Pair<'_, 'src, N, H, 1>> {
        let room = self.vacant::<H>(withheld)?;
        Pair::try_new(self, room, source.loan())
    }

    pub fn try_tail(&mut self, extent: usize, withheld: usize) -> Option<Tail<'_>> {
        let room = self.vacant::<0>(withheld)?;
        if extent > room || extent > u32::MAX as usize {
            return None;
        }
        let start = self.state.position(self.buf.len(), self.len());
        let bytes = self.buf[start..].get_mut(..extent)?;
        self.deferred = 0;
        Some(Tail(write::raw::spare((&mut self.deferred, bytes))))
    }

    pub fn publish(&mut self) {
        let len = mem::take(&mut self.deferred);
        self.state.extend(self.buf.len(), len as usize);
    }

    /// Publishes the reserved terminal bytes once, without capacity validation.
    pub fn finish(&mut self, source: &[u8; N]) {
        if !self.closed {
            sealed::append(self, &[source]);
            self.closed = true;
        }
    }
}

const _: () = {
    assert!(size_of::<Ring<17>>() == 5 * size_of::<usize>());
    assert!(size_of::<Option<Ring<17>>>() == size_of::<Ring<17>>());
    assert!(size_of::<Granted>() == 0);
};

pub struct Granted;

pub struct Pair<'ring, 'src, const N: usize, const H: usize, const C: usize = 0, R = usize> {
    ring: &'ring mut Ring<N>,
    source: Source<'src, C>,
    room: R,
}

pub(in crate::buffer) struct Source<'src, const C: usize> {
    slices: [&'src [u8]; 2],
    cursor: [&'src mut u8; C],
}

impl<'src> Source<'src, 1> {
    pub(in crate::buffer) fn new(bytes: &'src [u8], sent: &'src mut u8) -> Self {
        Self {
            slices: [bytes, &[]],
            cursor: [sent],
        }
    }
}

impl<const N: usize, const H: usize, const C: usize, R> Pair<'_, '_, N, H, C, R> {
    pub fn len(&self) -> usize {
        self.source.slices[0].len() + self.source.slices[1].len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<'ring, 'src, const N: usize, const H: usize, const C: usize> Pair<'ring, 'src, N, H, C> {
    fn try_new(ring: &'ring mut Ring<N>, room: usize, source: Source<'src, C>) -> Option<Self> {
        let pair = Self { ring, source, room };
        (room != 0 || pair.is_empty()).then_some(pair)
    }

    pub fn limit(self, ceiling: num::NonZero<usize>) -> Pair<'ring, 'src, N, H, C, Granted> {
        let limit = self.room.min(ceiling.get());
        let [first, second] = self.source.slices;
        let slices = if limit <= first.len() {
            [&first[..limit], &[][..]]
        } else {
            [first, &second[..(limit - first.len()).min(second.len())]]
        };
        Pair {
            ring: self.ring,
            source: Source {
                slices,
                ..self.source
            },
            room: Granted,
        }
    }
}

impl<const N: usize, const H: usize, const C: usize> Pair<'_, '_, N, H, C, Granted> {
    pub fn commit(mut self, header: [u8; H]) {
        let [first, second] = self.source.slices;
        if let [sent] = self.source.cursor.as_mut_slice() {
            sealed::append(self.ring, &[&header, first]);
            **sent += first.len() as u8;
        } else {
            sealed::append(self.ring, &[&header, first, second]);
        }
    }
}

pub struct Tail<'a>(write::raw::Spare<'a>);

pub struct Prefixed<'a, const H: usize> {
    prefix: &'a mut [mem::MaybeUninit<u8>; H],
    body: write::raw::Slice<'a>,
    written: &'a mut u32,
}

impl Tail<'_> {
    pub fn capacity(&self) -> usize {
        self.0.capacity as usize
    }

    pub fn spare(&mut self, retained: usize) -> write::raw::Spare<'_> {
        let mut spare = write::SpareExt::spare(&mut self.0);
        spare.capacity = (spare.capacity as usize).saturating_sub(retained) as u32;
        spare
    }

    pub fn try_prefixed<const H: usize>(&mut self, extent: usize) -> Option<Prefixed<'_, H>> {
        let (written, bytes) = write::raw::Writer::parts(&mut self.0);
        let (prefix, rest) = bytes.split_first_chunk_mut()?;
        Some(Prefixed {
            prefix,
            body: write::raw::Slice::uninit(rest.get_mut(..extent)?),
            written,
        })
    }

    pub fn defer(self) {
        *self.0.target = self.0.len;
    }
}

impl<const H: usize> Prefixed<'_, H> {
    pub fn body(&mut self) -> write::raw::Slice<'_, &mut usize> {
        self.body.reborrow()
    }

    pub fn finish(self, header: [u8; H], amount: usize) -> Result<(), consume::Error> {
        consume::Error::check(amount, self.body.len())?;
        self.prefix.write_copy_of_slice(&header);
        *self.written += (H + amount) as u32;
        Ok(())
    }
}

impl<const H: usize> AsRef<[u8]> for Prefixed<'_, H> {
    fn as_ref(&self) -> &[u8] {
        self.body.as_ref()
    }
}
