use std::{borrow::BorrowMut, mem::MaybeUninit, ops::Range};

use crate::{
    alloc::{self, tail},
    base::marker::ThreadBound,
    depot::array::Len,
};

#[derive(Clone, Copy)]
pub struct Span {
    start: u32,
    end: u32,
    _thread: ThreadBound,
}

type Slots<const N: usize> = [MaybeUninit<Span>; N];

struct Index<S, const N: usize> {
    base: u64,
    len: Len<N>,
    slots: S,
}

pub struct Store<const CAP: usize, const N: usize> {
    block: tail::raw::Block<Index<Slots<N>, N>, MaybeUninit<u8>>,
}

pub struct Shadow<'a, const CAP: usize, const N: usize>(Index<&'a mut Slots<N>, N>);

#[derive(Clone, Copy)]
pub struct Insert<const CAP: usize, const N: usize> {
    input: Span,
    merged: Span,
    first: u16,
    tail: u16,
    after: Len<N>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error;

impl<S: BorrowMut<Slots<N>>, const N: usize> Index<S, N> {
    fn new(base: u64, slots: S) -> Self {
        const { assert!(N <= u16::MAX as usize) };
        Self {
            base,
            len: Len::ZERO,
            slots,
        }
    }

    fn active(&self) -> &[Span] {
        unsafe { self.len.prefix(self.slots.borrow()).assume_init_ref() }
    }

    fn replace<const CAP: usize>(&mut self, edit: &Insert<CAP, N>) {
        let slots = self.slots.borrow_mut();
        let first = usize::from(edit.first);
        let tail = usize::from(edit.tail);
        if tail != first + 1 && tail < self.len.get() {
            slots.copy_within(tail..self.len.get(), first + 1);
        }
        slots[first].write(edit.merged);
        self.len = edit.after;
    }

    fn reset(&mut self, base: u64) {
        self.base = base;
        self.len = Len::ZERO;
    }

    fn consume(&mut self, next: u64) {
        let len = self.len.get();
        if len <= 1 {
            self.reset(next);
        } else {
            self.slots.borrow_mut().copy_within(1..len, 0);
            let Ok(left) = Len::try_from(len - 1) else {
                unreachable!("prefix")
            };
            self.len = left;
        }
    }
}

impl<'a, const CAP: usize, const N: usize> Shadow<'a, CAP, N> {
    pub fn new(base: u64, slots: &'a mut Slots<N>) -> Self {
        Self(Index::new(base, slots))
    }

    pub fn is_empty(&self) -> bool {
        self.0.len.is_empty()
    }

    pub fn reset(&mut self, base: u64) {
        self.0.reset(base);
    }

    pub fn consume(&mut self, next: u64) {
        self.0.consume(next);
    }

    pub fn front_len(&self, offset: u64) -> Result<Option<u64>, Error> {
        let pos = offset.checked_sub(self.0.base).ok_or(Error)?;
        if pos > CAP as u64 {
            return Err(Error);
        }
        Ok(match self.0.active().first() {
            Some(span) if u64::from(span.start) == pos => Some(u64::from(span.end - span.start)),
            _ => None,
        })
    }

    pub fn stage(&mut self, offset: u64, len: usize) -> Result<Insert<CAP, N>, Error> {
        const { assert!(CAP <= u32::MAX as usize) };
        let start = offset.checked_sub(self.0.base).ok_or(Error)?;
        let end = start.checked_add(len as u64).ok_or(Error)?;
        if end > CAP as u64 {
            return Err(Error);
        }
        let input = Span {
            start: start as u32,
            end: end as u32,
            _thread: ThreadBound::NEW,
        };
        let spans = self.0.active();
        let first = spans.partition_point(|span| span.end < input.start);
        let mut tail = first;
        let mut merged = input;
        for span in &spans[first..] {
            if span.start > input.end {
                break;
            }
            merged.start = merged.start.min(span.start);
            merged.end = input.end.max(span.end);
            tail += 1;
        }
        let after = Len::try_from(spans.len() - (tail - first) + 1).map_err(|_error| Error)?;
        let edit = Insert {
            input,
            merged,
            first: first as u16,
            tail: tail as u16,
            after,
        };
        self.0.replace(&edit);
        Ok(edit)
    }
}

impl<const CAP: usize, const N: usize> Insert<CAP, N> {
    fn fill(
        &self,
        data: &mut [MaybeUninit<u8>],
        body: &[u8],
        gap: Range<u32>,
    ) -> Result<(), Error> {
        let start = gap.start.checked_sub(self.input.start).ok_or(Error)?;
        let out = data
            .get_mut(gap.start as usize..gap.end as usize)
            .ok_or(Error)?;
        let bytes = body
            .get(start as usize..)
            .and_then(|tail| tail.get(..out.len()))
            .ok_or(Error)?;
        out.write_copy_of_slice(bytes);
        Ok(())
    }

    fn prior<'a>(&self, spans: &'a [Span]) -> Result<&'a [Span], Error> {
        let (prefix, right) = spans
            .split_at_checked(usize::from(self.tail))
            .ok_or(Error)?;
        let (left, prior) = prefix
            .split_at_checked(usize::from(self.first))
            .ok_or(Error)?;
        if left.len() + 1 + right.len() != self.after.get()
            || left.last().is_some_and(|s| s.end >= self.merged.start)
            || right.first().is_some_and(|s| s.start <= self.merged.end)
            || prior.first().is_some_and(|s| s.start < self.merged.start)
            || prior.last().is_some_and(|s| s.end > self.merged.end)
        {
            return Err(Error);
        }
        Ok(prior)
    }
}

impl<const CAP: usize, const N: usize> Store<CAP, N> {
    const PLAN: tail::Plan<Index<Slots<N>, N>, u8> = tail::Plan::fixed::<CAP>();
    pub const SIZE: usize = Self::PLAN.size();

    pub fn try_new(base: u64) -> Result<Self, alloc::Exhausted> {
        Ok(Self {
            block: Self::PLAN
                .try_allocate()?
                .init(Index::new(base, [MaybeUninit::uninit(); N])),
        })
    }

    pub fn shadow<'a>(&self, slots: &'a mut Slots<N>) -> Shadow<'a, CAP, N> {
        let live = tail::raw::View::new(&self.block).header();
        live.len
            .prefix_mut(slots)
            .copy_from_slice(live.len.prefix(&live.slots));
        Shadow(Index {
            base: live.base,
            len: live.len,
            slots,
        })
    }

    pub fn apply(&mut self, edit: Insert<CAP, N>, body: &[u8]) -> Result<(), Error> {
        let (index, data) = self.block.parts_mut();
        let prior = edit.prior(index.active())?;
        let width = (edit.input.end - edit.input.start) as usize;
        let body = &body[..body.len().min(width)];
        let mut at = edit.merged.start;
        for span in prior {
            if at < span.start {
                edit.fill(data, body, at..span.start)?;
            }
            at = span.end;
        }
        if at < edit.merged.end {
            edit.fill(data, body, at..edit.merged.end)?;
        }
        index.replace(&edit);
        Ok(())
    }

    pub fn front(&self) -> Option<&[u8]> {
        let view = tail::raw::View::new(&self.block);
        let span = view.header().active().first()?;
        let bytes = view
            .as_slice()
            .get(span.start as usize..span.end as usize)?;
        Some(unsafe { bytes.assume_init_ref() })
    }

    pub fn consume(&mut self, next: u64) {
        self.block.header_mut().consume(next);
    }
}
