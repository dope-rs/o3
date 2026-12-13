use std::{num::NonZero, ops::ControlFlow};

use crate::{
    alloc::{self, array},
    base::num::bounded,
};

const WIDTH: u32 = 14;
const MASK: u32 = (1 << WIDTH) - 1;
const NEXT: u32 = 4;
const PREV: u32 = NEXT + WIDTH;
const FREE: u32 = 4;
const QUEUED: u32 = 5;
const EMPTY: u16 = u16::MAX;
const REPEAT: u16 = 1 << 15;

type Label = bounded::raw::U32<0, 3>;

struct Row<T> {
    value: T,
    word: u32,
}

struct Heads {
    free: u16,
    ready: u16,
    cursor: u16,
}

pub struct Packed<T>(array::raw::Block<Row<T>, NonZero<u16>, Heads>);

pub enum Membership<'a, T> {
    Free,
    Queued(Ticket<'a, T, true>),
    Detached(Label, Ticket<'a, T, false>),
}

pub struct Ticket<'a, T, const LINKED: bool> {
    owner: &'a mut Packed<T>,
    index: u16,
}

pub struct Head<'a, T>(&'a mut Packed<T>);

fn links(next: u16, prev: u16, state: u32) -> u32 {
    (u32::from(prev) << PREV) | (u32::from(next) << NEXT) | state
}

fn splice<T>(rows: &mut [Row<T>], prev: u16, next: u16, (forward, back): (u16, u16)) {
    unsafe {
        let a = rows.get_unchecked_mut(usize::from(prev));
        a.word = (a.word & !(MASK << NEXT)) | (u32::from(forward) << NEXT);
        let b = rows.get_unchecked_mut(usize::from(next));
        b.word = (b.word & !(MASK << PREV)) | (u32::from(back) << PREV);
    }
}

fn remove<T>(rows: &mut [Row<T>], head: &mut u16, index: u16) {
    let word = unsafe { rows.get_unchecked(usize::from(index)).word };
    let next = ((word >> NEXT) & MASK) as u16;
    if next == index {
        *head = EMPTY;
    } else {
        let prev = (word >> PREV) as u16;
        splice(rows, prev, next, (next, prev));
        if *head == index {
            *head = next;
        }
    }
}

fn push<T>(rows: &mut [Row<T>], head: &mut u16, index: u16, state: u32, first: bool) {
    let word = if *head == EMPTY {
        *head = index;
        links(index, index, state)
    } else {
        let old = *head;
        let tail = (unsafe { rows.get_unchecked(usize::from(old)).word } >> PREV) as u16;
        splice(rows, tail, old, (index, index));
        if first {
            *head = index;
        }
        links(old, tail, state)
    };
    unsafe { rows.get_unchecked_mut(usize::from(index)).word = word };
}

impl<T: Copy> Packed<T> {
    pub const LIMIT: usize = 1 << WIDTH;

    pub fn try_new(count: NonZero<u16>, value: T) -> Result<Self, alloc::Error> {
        if usize::from(count.get()) > Self::LIMIT {
            return Err(alloc::Error::Overflow);
        }
        let heads = Heads {
            free: 0,
            ready: EMPTY,
            cursor: EMPTY,
        };
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(count, heads)?);
        let last = count.get() - 1;
        loop {
            let place = match fill.next() {
                ControlFlow::Continue(place) => place,
                ControlFlow::Break(block) => return Ok(Self(block)),
            };
            let index = place.index() as u16;
            let next = if index == last { 0 } else { index + 1 };
            let prev = if index == 0 { last } else { index - 1 };
            fill = place.insert(Row {
                value,
                word: links(next, prev, FREE),
            });
        }
    }

    pub fn capacity(&self) -> usize {
        self.0.len()
    }

    pub fn reserve(&mut self, label: Label) -> Option<(u16, T)> {
        let (heads, rows) = self.0.parts_mut();
        let index = heads.free;
        if index == EMPTY {
            return None;
        }
        remove(rows, &mut heads.free, index);
        let row = unsafe { rows.get_unchecked_mut(usize::from(index)) };
        row.word = label.get();
        Some((index, row.value))
    }

    fn member(&mut self, index: u16, word: u32) -> Membership<'_, T> {
        match word & 7 {
            FREE => Membership::Free,
            QUEUED => Membership::Queued(Ticket { owner: self, index }),
            _ => Membership::Detached(Label::mask(word), Ticket { owner: self, index }),
        }
    }

    pub fn get(&mut self, index: usize) -> Option<(T, Membership<'_, T>)> {
        let row = self.0.get(index)?;
        let (value, word) = (row.value, row.word);
        Some((value, self.member(index as u16, word)))
    }

    pub fn front(&mut self) -> Option<(u16, T, Head<'_, T>)> {
        let index = self.0.state().ready;
        if index == EMPTY {
            return None;
        }
        let value = unsafe { self.0.get_unchecked(usize::from(index)).value };
        Some((index, value, Head(self)))
    }

    pub fn scan(&mut self) {
        let cursor = &mut self.0.state_mut().cursor;
        *cursor = if *cursor == EMPTY {
            0
        } else {
            *cursor | REPEAT
        };
    }

    pub fn step(&mut self) -> Option<Membership<'_, T>> {
        let cursor = self.0.state().cursor;
        if cursor == EMPTY {
            return None;
        }
        let index = cursor & !REPEAT;
        self.0.state_mut().cursor = if index + 1 < self.0.extent().get() {
            cursor + 1
        } else if cursor & REPEAT != 0 {
            0
        } else {
            EMPTY
        };
        let word = unsafe { self.0.get_unchecked(usize::from(index)).word };
        Some(self.member(index, word))
    }

    pub fn is_empty(&self) -> bool {
        let heads = self.0.state();
        heads.ready == EMPTY && heads.cursor == EMPTY
    }
}

impl<T> Head<'_, T> {
    pub fn remove(self, label: Label) {
        let Self(owner) = self;
        let (heads, rows) = owner.0.parts_mut();
        let index = heads.ready;
        remove(rows, &mut heads.ready, index);
        unsafe { rows.get_unchecked_mut(usize::from(index)).word = label.get() };
    }
}

impl<T> Ticket<'_, T, false> {
    pub fn mark(self, label: Label) {
        unsafe { self.owner.0.get_unchecked_mut(usize::from(self.index)).word = label.get() };
    }

    pub fn enqueue(self) {
        let (heads, rows) = self.owner.0.parts_mut();
        push(rows, &mut heads.ready, self.index, QUEUED, false);
    }
}

impl<T, const LINKED: bool> Ticket<'_, T, LINKED> {
    pub fn set(&mut self, value: T) {
        unsafe {
            self.owner
                .0
                .get_unchecked_mut(usize::from(self.index))
                .value = value
        };
    }

    pub fn recycle(self, first: bool) {
        let (heads, rows) = self.owner.0.parts_mut();
        if LINKED {
            remove(rows, &mut heads.ready, self.index);
        }
        push(rows, &mut heads.free, self.index, FREE, first);
    }
}

const _: () = {
    assert!(size_of::<Row<u32>>() == 8);
    assert!(size_of::<Packed<u32>>() == 2 * size_of::<usize>());
    assert!(size_of::<Head<'_, u32>>() == size_of::<usize>());
};
