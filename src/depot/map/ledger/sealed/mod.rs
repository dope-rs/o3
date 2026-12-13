use std::num::NonZero;

use crate::{
    alloc::Blank,
    base::marker::ThreadBound,
    depot::map::ledger::{Format, Mode, sealed::cursor::Cursor},
};

mod cursor;
pub(super) mod drafts;
pub(super) mod modes;
pub(super) mod rows;
pub(super) mod session;
pub(super) mod stages;
pub(super) mod tables;

#[derive(Clone, Copy)]
struct Shape {
    capacity: u32,
    arena: u32,
    period: NonZero<u32>,
}

struct Header<F: Format> {
    value: F::Header,
    _bound: ThreadBound,
    shape: Shape,
    live: Live,
    pending: <F::Mode as Mode>::Pending,
}

#[derive(Clone, Copy)]
struct Live {
    front: NonZero<u32>,
    len: u32,
    tail: Cursor,
    size: u32,
    limit: u32,
}

#[derive(Clone, Copy)]
struct Record<M: Mode> {
    start: Cursor,
    packed: u32,
    chain: M::Link,
}

impl<M: Mode> Blank for Record<M> {
    const BLANK: Self = Self {
        start: Cursor(0),
        packed: 0,
        chain: M::Link::BLANK,
    };
}

impl Shape {
    fn older(self, front: NonZero<u32>, count: u32) -> NonZero<u32> {
        let code = front.get() + count;
        let period = self.period.get();
        let n = if code > period { code - period } else { code };
        NonZero::<u32>::MIN.saturating_add(n - 1)
    }

    fn newer(self, row: NonZero<u32>) -> NonZero<u32> {
        NonZero::new(row.get() - 1).unwrap_or(self.period)
    }
}

impl Live {
    fn reset(&mut self) {
        self.len = 0;
        self.size = 0;
        self.tail = Cursor(0);
    }
}
