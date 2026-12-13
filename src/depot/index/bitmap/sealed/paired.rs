use std::{cell::Cell, num::NonZero};

use crate::{
    alloc::{self, array},
    depot::{
        self, Bounds,
        index::bitmap::{self, Access},
    },
};

#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
pub enum Side {
    A,
    B,
}

impl Side {
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

type Code = NonZero<u32>;

const FIRST: Code = Code::MIN;
const PER_WORD: u32 = usize::BITS / 2;
const LOW: usize = usize::MAX / 3;

pub struct Paired<S>(Storage<S>);

struct Storage<S>(array::raw::Block<Cell<usize>, bitmap::Pair, State<S>>);

struct State<S> {
    capacity: Code,
    cursors: [Cell<Code>; 2],
    value: S,
}

pub struct Entry<'a, S> {
    row: bitmap::raw::Row<&'a Storage<S>>,
    shift: u32,
}

unsafe impl<S> bitmap::raw::Words for Storage<S> {
    type Plane = Side;
    type Size = Code;

    fn shape(&self) -> bitmap::Shape<Code> {
        self.0.extent().shape()
    }

    fn words(&self, side: Side) -> &[bitmap::Word] {
        let shape = self.shape();
        let start = shape.bits() + side as usize * shape.words();
        let cells: &[Cell<usize>] = &self.0;
        Self::from_cells(unsafe { cells.get_unchecked(start..start + shape.words()) })
    }
}

impl<S> Paired<S> {
    pub fn try_new(capacity: Code, value: S) -> Result<Self, alloc::Error> {
        let state = State {
            capacity,
            cursors: [const { Cell::new(FIRST) }; 2],
            value,
        };
        let cells = array::raw::Block::try_new(bitmap::Pair::new(capacity), state)?;
        Ok(Self(Storage(array::raw::Fill::new(cells).blank())))
    }

    pub fn state(&self) -> &S {
        &self.0.0.state().value
    }

    pub fn is_empty(&self, side: Side) -> bool {
        self.0.is_empty(side)
    }

    pub fn try_entry(&self, code: Code) -> Result<Entry<'_, S>, Bounds> {
        let capacity = self.0.0.state().capacity;
        if code > capacity {
            return Err(Bounds {
                index: code.get() as usize - 1,
                capacity: capacity.get() as usize,
            });
        }
        Ok(self.entry(code))
    }

    fn entry(&self, code: Code) -> Entry<'_, S> {
        let index = code.get() - 1;
        let row = FIRST.saturating_add(index / PER_WORD);
        Entry {
            row: bitmap::raw::Row::from_source(unsafe {
                depot::raw::Proof::physical(&self.0, row)
            }),
            shift: (index % PER_WORD) * 2,
        }
    }

    pub fn take(&self, side: Side) -> Option<Code> {
        let state = self.0.0.state();
        let cursor = &state.cursors[side as usize];
        let start = cursor.get();
        let hit = match self.entry(start).take(side) {
            None if start != FIRST => self.entry(FIRST).take(side)?,
            other => other?,
        };
        cursor.set(if hit < state.capacity {
            hit.saturating_add(1)
        } else {
            FIRST
        });
        Some(hit)
    }
}

impl<'a, S> Entry<'a, S> {
    fn word(row: bitmap::raw::Row<&'a Storage<S>>) -> &'a Cell<usize> {
        let set = *row.source();
        let cells: &[Cell<usize>] = &set.0;
        unsafe { cells.get_unchecked(row.index()) }
    }

    fn publish<const SET: bool>(
        row: bitmap::raw::Row<&Storage<S>>,
        word: &Cell<usize>,
        side: Side,
        before: usize,
        after: usize,
    ) {
        word.set(after);
        let stable = if SET { before } else { after };
        if stable & (LOW << side as u8) == 0 {
            row.update::<SET>(side);
        }
    }

    pub fn insert(&self, side: Side) {
        let word = Self::word(self.row);
        let current = word.get();
        if current & (3usize << self.shift) == 0 {
            let next = current | (1usize << (self.shift + side as u32));
            Self::publish::<true>(self.row, word, side, current, next);
        }
    }

    pub fn remove(&self) -> Option<Side> {
        let word = Self::word(self.row);
        let current = word.get();
        let bits = current & (3usize << self.shift);
        if bits == 0 {
            return None;
        }
        let side = if bits & LOW != 0 { Side::A } else { Side::B };
        Self::publish::<false>(self.row, word, side, current, current & !bits);
        Some(side)
    }

    fn take(self, side: Side) -> Option<Code> {
        let mask = LOW << side as u8;
        let word = Self::word(self.row);
        let current = word.get();
        let selected = current & mask & (usize::MAX << self.shift);
        let (row, word, current, bits) = if selected != 0 {
            (self.row, word, current, selected)
        } else {
            let row = (*self.row.source()).find(side, self.row.index() + 1)?;
            let word = Self::word(row);
            let current = word.get();
            (row, word, current, current & mask)
        };
        let bit = bits.trailing_zeros();
        Self::publish::<false>(row, word, side, current, current & !(1usize << bit));
        let index = row.index() as u32 * PER_WORD + bit / 2;
        Some(unsafe { Code::new_unchecked(index + 1) })
    }
}
