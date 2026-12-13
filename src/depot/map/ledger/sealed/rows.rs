use std::num::NonZero;

use crate::depot::map::ledger::sealed::{Format, Header, Record, cursor::Cursor};

#[derive(Clone, Copy)]
pub(super) struct Read<'a, F: Format> {
    pub(super) head: &'a Header<F>,
    pub(super) rows: &'a [Record<F::Mode>],
    pub(super) data: &'a [u8],
}

impl<'a, F: Format> Read<'a, F> {
    pub(super) fn relative(self, index: u32) -> Entry<'a, F> {
        let at = self.head.shape.older(self.head.live.front, index);
        Entry { read: self, at }
    }

    pub(super) fn row(self, at: NonZero<u32>) -> &'a Record<F::Mode> {
        unsafe { self.rows.get_unchecked((at.get() - 1) as usize) }
    }

    pub(super) fn span(self, at: Cursor, len: u32) -> (&'a [u8], &'a [u8]) {
        unsafe { at.span(self.data, len as usize) }
    }

    pub(super) fn suffix(self, at: Cursor, split: u32, len: u32) -> (&'a [u8], &'a [u8]) {
        let start = at.advance(split as usize, self.data.len());
        self.span(start, len - split)
    }
}

#[derive(Clone, Copy)]
pub struct Entry<'a, F: Format> {
    pub(super) read: Read<'a, F>,
    pub(super) at: NonZero<u32>,
}

#[derive(Clone, Copy)]
pub struct Parts<'a> {
    pub prefix: (&'a [u8], &'a [u8]),
    pub suffix: (&'a [u8], &'a [u8]),
    pub flags: u8,
}

impl<'a, F: Format> Entry<'a, F> {
    pub(super) fn row(self) -> &'a Record<F::Mode> {
        self.read.row(self.at)
    }

    pub(super) fn prefix(self) -> u32 {
        self.row().packed & ((1 << F::BITS) - 1)
    }

    pub(super) fn bytes(self) -> u32 {
        let shape = self.read.head.shape;
        let live = &self.read.head.live;
        let end = if self.at == live.front {
            live.tail
        } else {
            self.read.row(shape.newer(self.at)).start
        };
        let bytes = self.row().start.distance(end, shape.arena);
        if bytes == 0 && live.len == 1 {
            live.size - F::CHARGE
        } else {
            bytes
        }
    }

    pub fn parts(self) -> Parts<'a> {
        let row = self.row();
        let split = self.prefix();
        Parts {
            prefix: self.read.span(row.start, split),
            suffix: self.read.suffix(row.start, split, self.bytes()),
            flags: (row.packed >> F::BITS) as u8,
        }
    }
}
