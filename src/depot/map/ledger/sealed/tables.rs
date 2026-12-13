use std::num::NonZero;

use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::capacity::Count,
    depot::map::{
        self,
        keyed::{Halves, PlaneError, PlanePlan, Planes},
        ledger::{
            Capacity, Chain, CopyError, Direct, Entry, Format, Index, Mode, Pending, Staged,
            sealed::{Header, Live, Record, Shape, cursor::Cursor, modes::Sealed, rows::Read},
        },
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    Capacity {
        actual: usize,
        maximum: usize,
    },
    Bytes {
        data: usize,
        arenas: usize,
        maximum: usize,
    },
    Plan(PlaneError),
}

type Cell<F> = <<F as Format>::Mode as Mode>::Index;

#[derive(Clone, Copy)]
pub struct Plan<F: Format> {
    backing: PlanePlan<Header<F>, Record<F::Mode>, Cell<F>>,
    shape: Shape,
}

pub struct Table<F: Format> {
    pub(super) block: Planes<Header<F>, Record<F::Mode>, Cell<F>>,
}

pub(super) struct Edit<'a, F: Format> {
    pub(super) head: &'a mut Header<F>,
    rows: &'a mut [Record<F::Mode>],
    index: Halves<'a, Cell<F>>,
    pub(super) data: &'a mut [u8],
}

impl<F: Format> Plan<F> {
    pub fn try_new(capacity: usize) -> Result<Self, PlanError> {
        const {
            assert!(F::CHARGE >= 4);
            assert!(u32::MAX / F::CHARGE <= map::Plan::MAX.get() as u32);
            assert!(F::BITS >= 24 && F::BITS < 32);
        }
        let maximum = u32::MAX as usize;
        if capacity > maximum {
            return Err(PlanError::Capacity {
                actual: capacity,
                maximum,
            });
        }
        let arenas = F::Mode::ARENAS;
        let data = capacity.saturating_sub(F::CHARGE as usize);
        let arena = data
            .checked_mul(arenas)
            .filter(|size| *size <= maximum)
            .ok_or(PlanError::Bytes {
                data,
                arenas,
                maximum,
            })? as u32;
        let rows = capacity as u32 / F::CHARGE;
        let plan = map::Plan {
            capacity: Count::new(rows),
        };
        let backing = PlanePlan::try_new(plan, arena, maximum).map_err(PlanError::Plan)?;
        Ok(Self {
            backing,
            shape: Shape {
                capacity: capacity as u32,
                arena,
                period: NonZero::<u32>::MIN.saturating_add(rows.saturating_sub(1)),
            },
        })
    }

    pub const fn capacity(self) -> usize {
        self.shape.capacity as usize
    }
    pub const fn arena_bytes(self) -> usize {
        self.shape.arena as usize
    }
    pub const fn index_bytes(self) -> usize {
        self.backing.index_bytes()
    }
    pub const fn tail_bytes(self) -> usize {
        self.backing.tail_bytes()
    }
    pub const fn size(self) -> usize {
        self.backing.size()
    }

    pub fn try_allocate(
        self,
        limit: usize,
        value: F::Header,
    ) -> Result<Table<F>, alloc::Exhausted> {
        let head = Header {
            value,
            _bound: ThreadBound::NEW,
            shape: self.shape,
            live: Live {
                front: NonZero::<u32>::MIN,
                len: 0,
                tail: Cursor(0),
                size: 0,
                limit: limit.min(self.capacity()) as u32,
            },
            pending: Default::default(),
        };
        Ok(Table {
            block: self.backing.try_allocate(head)?,
        })
    }
}

impl<F: Format> Table<F> {
    pub(super) fn read(&self) -> Read<'_, F> {
        let block = self.block.view();
        let (rows, data) = block.parts();
        Read {
            head: block.header(),
            rows,
            data,
        }
    }
    pub fn get(&self, index: usize) -> Option<Entry<'_, F>> {
        let read = self.read();
        if index >= read.head.live.len as usize {
            return None;
        }
        Some(read.relative(index as u32))
    }
    pub fn header(&self) -> &F::Header {
        &self.block.view().header().value
    }
    pub fn header_mut(&mut self) -> &mut F::Header {
        &mut self.block.header_mut().value
    }
    pub fn len(&self) -> usize {
        self.block.view().header().live.len as usize
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn size(&self) -> usize {
        self.block.view().header().live.size as usize
    }
    pub fn limit(&self) -> usize {
        self.block.view().header().live.limit as usize
    }
    pub fn capacity(&self) -> usize {
        self.block.view().header().shape.capacity as usize
    }

    pub fn set_limit(&mut self, limit: usize) {
        let mut edit = self.edit();
        let next = limit.min(edit.head.shape.capacity as usize) as u32;
        edit.head.live.limit = next;
        edit.trim::<false>(next);
    }

    pub(super) fn edit(&mut self) -> Edit<'_, F> {
        let (head, rows, index, data) = self.block.parts_mut();
        Edit {
            head,
            rows,
            index,
            data,
        }
    }

    pub fn newest_size(&self, count: usize) -> usize {
        if count == 0 {
            return 0;
        }
        let read = self.read();
        let live = &read.head.live;
        if count >= live.len as usize {
            return live.size as usize;
        }
        let entry = read.relative(count as u32 - 1);
        let bytes = entry.row().start.distance(live.tail, read.head.shape.arena);
        count * F::CHARGE as usize + bytes as usize
    }
}

impl<F: Format<Mode = Staged>> Sealed for Table<F> {}
impl<F: Format<Mode = Staged>> Sealed for &mut Table<F> {}

impl<F: Format<Mode = Staged>> Table<F> {
    pub(super) fn copy<const PREFIX: bool>(
        &mut self,
        index: usize,
    ) -> Result<(Pending, u8), Index> {
        let entry = self.get(index).ok_or_else(|| Index {
            index,
            len: self.len(),
        })?;
        let split = entry.prefix();
        let len = if PREFIX { split } else { entry.bytes() };
        let row = entry.row();
        let flags = (row.packed >> F::BITS) as u8;
        let source = row.start;
        let edit = self.edit();
        let start = edit.head.live.tail;
        let tail = unsafe { start.duplicate(edit.data, source, len as usize) };
        Ok((Pending { tail, len, split }, flags))
    }

    pub(super) fn publish(&mut self, pending: Pending, flags: u8) {
        let mut edit = self.edit();
        let row = Record {
            start: edit.head.live.tail,
            packed: pending.split | (u32::from(flags) << F::BITS),
            chain: (),
        };
        edit.trim::<false>(edit.head.live.limit - F::CHARGE - pending.len);
        edit.publish(edit.vacancy(), row, pending.tail, pending.len);
    }

    pub fn duplicate(&mut self, index: usize) -> Result<(), CopyError> {
        Capacity::admit(self, 0).map_err(CopyError::Capacity)?;
        let (pending, flags) = self.copy::<false>(index).map_err(CopyError::Index)?;
        self.publish(pending, flags);
        Ok(())
    }

    pub fn reject(&mut self) {
        self.block.header_mut().live.reset();
    }
}

impl<F: Format> Edit<'_, F> {
    pub(super) fn trim<const COUNT: bool>(&mut self, limit: u32) {
        let live = &mut self.head.live;
        if (COUNT && limit == 0) || (!COUNT && live.size <= limit) {
            return;
        }
        let shape = self.head.shape;
        let mut at = shape.older(live.front, live.len - 1);
        let mut left = if COUNT { limit } else { live.len };
        loop {
            let row = unsafe { self.rows.get_unchecked((at.get() - 1) as usize) };
            if let Some((index, chain)) = F::Mode::indexed(&mut self.index, row.chain) {
                chain.remove(index, at);
            }
            at = shape.newer(at);
            left -= 1;
            if COUNT && left != 0 {
                continue;
            }
            let len = if COUNT { live.len - limit } else { left };
            if len == 0 {
                live.reset();
                return;
            }
            let start = unsafe { self.rows.get_unchecked((at.get() - 1) as usize) }.start;
            let size = len * F::CHARGE + start.distance(live.tail, shape.arena);
            if COUNT || size <= limit {
                live.len = len;
                live.size = size;
                return;
            }
        }
    }

    fn vacancy(&self) -> NonZero<u32> {
        self.head.shape.newer(self.head.live.front)
    }

    fn publish(&mut self, at: NonZero<u32>, row: Record<F::Mode>, tail: Cursor, bytes: u32) {
        unsafe { *self.rows.get_unchecked_mut((at.get() - 1) as usize) = row };
        let live = &mut self.head.live;
        live.front = at;
        live.tail = tail;
        live.len += 1;
        live.size += bytes + F::CHARGE;
    }
}

impl<F: Format<Mode = Direct>> Edit<'_, F> {
    pub(super) fn append(
        &mut self,
        field: [&[u8]; 2],
        prefix: Option<u32>,
        exact: u32,
        flags: u8,
        len: u32,
    ) {
        let at = self.vacancy();
        let start = self.head.live.tail;
        let tail = unsafe { start.write(self.data, field[0]).write(self.data, field[1]) };
        let source = Read {
            head: self.head,
            rows: self.rows,
            data: self.data,
        };
        let chain = Chain::bind(source, &mut self.index, at, field, prefix, exact);
        for lane in 0..2 {
            if let Some(prior) = chain.older(lane) {
                let row = unsafe { self.rows.get_unchecked_mut((prior.get() - 1) as usize) };
                row.chain.retire(lane);
            }
        }
        let packed = field[0].len() as u32 | (u32::from(flags) << F::BITS);
        self.publish(
            at,
            Record {
                start,
                packed,
                chain,
            },
            tail,
            len,
        );
    }
}
