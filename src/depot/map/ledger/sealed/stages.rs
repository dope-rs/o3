use std::borrow::BorrowMut;

use crate::{
    depot::map::ledger::{
        Format, Staged, Table,
        sealed::{Header, cursor::Cursor, modes::Sealed},
    },
    mem::Rejected,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capacity {
    pub required: usize,
    pub limit: usize,
}

impl Capacity {
    pub(super) fn admit<F: Format>(table: &Table<F>, len: u32) -> Result<(), Self> {
        let limit = table.limit();
        let required = F::CHARGE as usize + len as usize;
        if required > limit {
            return Err(Self { required, limit });
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Index {
    pub index: usize,
    pub len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefix {
    pub actual: usize,
    pub limit: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub requested: usize,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError {
    Capacity(Capacity),
    Index(Index),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceError {
    Capacity(Capacity),
    Prefix(Prefix),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    Capacity { required: usize, limit: usize },
    Length { len: usize, additional: usize },
}

#[derive(Clone, Copy, Default)]
pub struct Pending {
    pub(super) tail: Cursor,
    pub(super) len: u32,
    pub(super) split: u32,
}

pub struct Window<'a, F: Format<Mode = Staged>>(pub(super) &'a mut Table<F>);

pub struct Writer<'a, F: Format<Mode = Staged>> {
    head: &'a mut Header<F>,
    data: &'a mut [u8],
    tail: Cursor,
    len: u32,
}

pub trait Access: Sealed + BorrowMut<Table<Self::Format>> {
    type Format: Format<Mode = Staged>;
}

pub trait Backing: Access {}

impl<F: Format<Mode = Staged>> Backing for Table<F> {}
impl<F: Format<Mode = Staged>> Backing for &mut Table<F> {}

impl<F: Format<Mode = Staged>> Access for Table<F> {
    type Format = F;
}

impl<F: Format<Mode = Staged>> Access for &mut Table<F> {
    type Format = F;
}

pub struct Active<T>(pub(super) T);

pub(super) fn split<F: Format>(actual: usize) -> Result<u32, Prefix> {
    let limit = (1 << F::BITS) - 1;
    if actual > limit {
        return Err(Prefix { actual, limit });
    }
    Ok(actual as u32)
}

impl Pending {
    pub(super) fn commit<F: Format<Mode = Staged>>(table: &mut Table<F>, flags: u8) {
        table.publish(table.block.view().header().pending, flags);
    }
}

impl<T: Backing> Active<T> {
    pub fn commit(mut self, flags: u8) -> T {
        Pending::commit(self.0.borrow_mut(), flags);
        self.0
    }

    pub fn discard(self) -> T {
        self.0
    }
}

impl<T: Access> Active<T> {
    pub fn try_begin(mut table: T) -> Result<Self, Rejected<T, Capacity>> {
        if let Err(cause) = Capacity::admit(table.borrow(), 0) {
            return Err(Rejected::new(table, cause));
        }
        let head = table.borrow_mut().block.header_mut();
        head.pending = Pending {
            tail: head.live.tail,
            ..Pending::default()
        };
        Ok(Self(table))
    }

    pub fn table(&self) -> &Table<T::Format> {
        self.0.borrow()
    }

    pub fn header_mut(&mut self) -> &mut <T::Format as Format>::Header {
        self.0.borrow_mut().header_mut()
    }

    pub fn writer(&mut self) -> Writer<'_, T::Format> {
        Window(self.0.borrow_mut()).writer()
    }

    pub fn pending(&self) -> (&[u8], &[u8]) {
        let read = self.table().read();
        read.span(read.head.live.tail, read.head.pending.len)
    }

    pub fn prefix(&self) -> (&[u8], &[u8]) {
        let read = self.table().read();
        read.span(read.head.live.tail, read.head.pending.split)
    }

    pub fn suffix(&self) -> (&[u8], &[u8]) {
        let read = self.table().read();
        let pending = &read.head.pending;
        read.suffix(read.head.live.tail, pending.split, pending.len)
    }

    pub fn seal_prefix(&mut self) -> Result<(), Prefix> {
        let pending = &mut self.0.borrow_mut().block.header_mut().pending;
        pending.split = split::<T::Format>(pending.len as usize)?;
        Ok(())
    }

    pub fn truncate(&mut self, len: usize) -> Result<bool, Range> {
        let head = self.0.borrow_mut().block.header_mut();
        let Pending {
            split: start,
            len: end,
            ..
        } = head.pending;
        if !(start as usize..=end as usize).contains(&len) {
            return Err(Range {
                requested: len,
                start,
                end,
            });
        }
        if len == end as usize {
            return Ok(false);
        }
        head.pending.tail = head.live.tail.advance(len, head.shape.arena as usize);
        head.pending.len = len as u32;
        Ok(true)
    }

    pub fn copy_prefix(&mut self, index: usize) -> Result<u8, Index> {
        let table = self.0.borrow_mut();
        let (pending, flags) = table.copy::<true>(index)?;
        table.block.header_mut().pending = pending;
        Ok(flags)
    }

    pub fn set_prefix(&mut self, [a, b]: [&[u8]; 2]) -> Result<(), ReplaceError> {
        let len = split::<T::Format>(a.len() + b.len()).map_err(ReplaceError::Prefix)?;
        let table = self.0.borrow_mut();
        Capacity::admit(table, len).map_err(ReplaceError::Capacity)?;
        let edit = table.edit();
        let start = edit.head.live.tail;
        let tail = unsafe { start.write(edit.data, a).write(edit.data, b) };
        edit.head.pending = Pending {
            tail,
            len,
            split: len,
        };
        Ok(())
    }
}

impl<'a, F: Format<Mode = Staged>> Window<'a, F> {
    pub fn writer(self) -> Writer<'a, F> {
        let edit = self.0.edit();
        Writer {
            tail: edit.head.pending.tail,
            len: edit.head.pending.len,
            head: edit.head,
            data: edit.data,
        }
    }
}

impl<'a, F: Format<Mode = Staged>> Writer<'a, F> {
    pub fn header_mut(&mut self) -> &mut F::Header {
        &mut self.head.value
    }

    pub fn rollback(self) -> &'a mut F::Header {
        self.head.pending.tail = self.tail;
        self.head.pending.len = self.len;
        &mut self.head.value
    }

    pub fn try_write<const N: usize>(&mut self, input: [&[u8]; N]) -> Result<(), WriteError> {
        let add = |len: usize, extra| {
            len.checked_add(extra).ok_or(WriteError::Length {
                len,
                additional: extra,
            })
        };
        let extra = input
            .iter()
            .try_fold(0, |len, bytes| add(len, bytes.len()))?;
        let len = add(self.head.pending.len as usize, extra)?;
        let required = add(len, F::CHARGE as usize)?;
        let limit = self.head.live.limit as usize;
        if required > limit {
            return Err(WriteError::Capacity { required, limit });
        }
        let pending = &mut self.head.pending;
        let mut tail = pending.tail;
        for bytes in input {
            tail = unsafe { tail.write(self.data, bytes) };
        }
        pending.tail = tail;
        pending.len = len as u32;
        Ok(())
    }
}
