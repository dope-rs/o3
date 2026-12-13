use crate::{
    base::Either,
    buffer::{
        self, hold,
        segments::{
            self, scatter,
            scatter::lanes::{Member, State},
        },
        write::{self, Sink as _, consume},
    },
    depot::{self, arena::linked, array, capacity, queue::pool},
    mem::{credit, slot},
};
use std::{borrow::BorrowMut, convert::Infallible, num::NonZero, ops::ControlFlow};

pub struct Trim<const N: usize> {
    pub front: usize,
    pub resident: usize,
    pub segments: usize,
    pub proof: [hold::Charge; N],
}

type Release<'a, 'd, const N: usize> =
    ControlFlow<(slot::Occupied<'a, Member<'d>>, usize), Trim<N>>;

pub struct Binding<'a, 'd: 'a>(
    pub(in crate::buffer::segments::scatter::lanes) pool::Lane<'a, Member<'d>, State>,
);

type Bound<'a, 'd> = linked::raw::Bound<'a, Member<'d>>;

pub struct Reserve<'a, 'd: 'a>(linked::raw::Reserve<Member<'d>, Bound<'a, 'd>>);

pub struct Vacant<'a, 'd: 'a>(linked::raw::Vacant<Member<'d>, Bound<'a, 'd>>);

impl<'d> Reserve<'_, 'd> {
    pub fn vacant(&mut self) -> Option<Vacant<'_, 'd>> {
        self.0.take_vacant().map(Vacant)
    }
}

impl<'d> Vacant<'_, 'd> {
    pub fn append(self, member: Member<'d>) {
        self.0.append(member);
    }
}

impl<'a, 'd> Binding<'a, 'd> {
    pub fn try_reserve(self, count: capacity::Count) -> Result<Reserve<'a, 'd>, credit::Error> {
        self.0.try_reserve(count).map(Reserve)
    }

    pub fn vacant(&mut self) -> Option<Vacant<'_, 'd>> {
        self.0.vacant().map(Vacant)
    }

    pub fn try_extend<const N: usize>(
        &mut self,
        source: &mut array::IntoIter<Member<'d>, N>,
    ) -> Result<(), credit::Error> {
        self.0.borrow_mut().try_extend(source)
    }

    pub fn seek(&mut self, offset: u64) -> Option<Spans<'_, 'd>> {
        scatter::raw::Anchor::seek(self.0.borrow_mut(), offset)
    }

    pub fn replay(&self, offset: u64) -> Option<Spans<'_, 'd>> {
        scatter::raw::Anchor::replay(pool::View::from(&self.0), offset)
    }

    pub fn pop_front(&mut self) -> Option<slot::Occupied<'_, Member<'d>>> {
        Some(scatter::raw::Anchor::pop(self.0.front_mut()?))
    }

    pub fn retire<const N: usize>(
        &mut self,
        front: usize,
        ack: NonZero<usize>,
    ) -> Option<Result<Release<'_, 'd, N>, depot::Bounds>> {
        Some(scatter::raw::Anchor::retire(
            self.0.front_mut()?,
            front,
            ack,
        ))
    }
}

type Span<'a, 'd> = Either<segments::raw::Cursor<'a, 'd, Infallible>, &'a [u8]>;

pub struct Spans<'a, 'd: 'a> {
    pub(in crate::buffer::segments::scatter) first: Option<Span<'a, 'd>>,
    pub(in crate::buffer::segments::scatter) rest: linked::Iter<'a, Member<'d>>,
}

impl Spans<'_, '_> {
    pub fn try_write<const H: usize, L: BorrowMut<N>, N: buffer::raw::Length>(
        mut self,
        target: &mut write::raw::Slice<'_, L, N>,
        parts: [&[u8]; H],
        count: NonZero<usize>,
    ) -> Result<(), consume::Error> {
        use buffer::raw::Scatter as _;
        use write::raw::Writer as _;
        let (len, out) = target.parts();
        let head = consume::Error::checked_end(0, out.len(), &parts)?;
        consume::Error::check(count.get(), out.len() - head)?;
        let mut cursor = unsafe { write::raw::Cursor::new(out) };
        cursor.write_slices(parts)?;
        let mut left = count.get();
        while left != 0 {
            let Some(mut span) = self.next() else {
                return Err(consume::Error::new(count, count.get() - left));
            };
            let chunks = span.take_bytes(left);
            left -= chunks.len();
            for chunk in chunks {
                cursor.write_slice(chunk.bytes())?;
            }
        }
        *len = N::from_usize(len.into_usize() + head + count.get());
        Ok(())
    }
}

impl<'a, 'd> Iterator for Spans<'a, 'd> {
    type Item = Span<'a, 'd>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(first) = self.first.take() {
            return Some(first);
        }
        loop {
            match self.rest.next()?.view() {
                Either::Left(data) => return Some(Either::Left(buffer::raw::Chunks::chunks(data))),
                Either::Right([]) => {}
                Either::Right(bytes) => return Some(Either::Right(bytes)),
            }
        }
    }
}
