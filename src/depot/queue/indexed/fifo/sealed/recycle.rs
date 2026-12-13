use std::{mem, ops::ControlFlow};

use crate::{
    alloc::{self, array},
    base::num::bounded,
    depot::{arena::slab::key, capacity, queue::indexed::fifo},
};

type Index = bounded::raw::U32<0, { u32::MAX - 1 }>;
type Handle<Tag, const MAX: u32> = key::Handle<Tag, MAX, Index>;

struct Chain<Tag, const MAX: u32> {
    front: Handle<Tag, MAX>,
    back: Index,
}

struct Live<T, P, const MAX: u32> {
    epoch: key::Generation<MAX>,
    value: T,
    phase: P,
}

enum Row<T, P, Tag, const MAX: u32> {
    Idle,
    Next(Handle<Tag, MAX>),
    Active(Live<T, P, MAX>),
}

pub struct Recycle<T, P, Tag = (), const MAX: u32 = { u32::MAX }> {
    rows: array::raw::Block<Row<T, P, Tag, MAX>, capacity::Count>,
    chain: Option<Chain<Tag, MAX>>,
}

pub struct Active<'a, T, P, const MAX: u32 = { u32::MAX }>(&'a mut Live<T, P, MAX>);

pub struct Available<'a, T, P, Tag, const MAX: u32> {
    chain: &'a mut Option<Chain<Tag, MAX>>,
    row: &'a mut Row<T, P, Tag, MAX>,
    key: Handle<Tag, MAX>,
    back: Index,
}

pub struct Retired<'a, T, P, Tag, const MAX: u32> {
    queue: &'a mut Recycle<T, P, Tag, MAX>,
    key: Handle<Tag, MAX>,
}

impl<T, P, Tag, const MAX: u32> Recycle<T, P, Tag, MAX> {
    pub const ROW_SIZE: usize = mem::size_of::<Row<T, P, Tag, MAX>>();

    pub fn try_new(count: capacity::Count) -> Result<Self, alloc::Error> {
        let epoch = key::Generation::MIN;
        let chain = count.nonzero().map(|last| Chain {
            front: key::Handle::from_index(Index::exact::<0>(), epoch),
            back: Index::from_one(last),
        });
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(count, ())?);
        loop {
            let vacant = match fill.next() {
                ControlFlow::Break(rows) => return Ok(Self { rows, chain }),
                ControlFlow::Continue(vacant) => vacant,
            };
            let next = fifo::raw::successor(&vacant);
            fill = vacant.insert(match next {
                Some(link) => Row::Next(key::Handle::from_index(Index::from_one(link), epoch)),
                None => Row::Idle,
            });
        }
    }

    pub const fn capacity(&self) -> capacity::Count {
        *self.rows.extent()
    }

    pub fn first(&self) -> Option<Handle<Tag, MAX>> {
        Some(self.chain.as_ref()?.front)
    }

    pub fn front(&mut self) -> Option<Available<'_, T, P, Tag, MAX>> {
        let Chain { front: key, back } = *self.chain.as_ref()?;
        let row = unsafe { self.rows.get_unchecked_mut(key.index().into_usize()) };
        Some(Available {
            chain: &mut self.chain,
            row,
            key,
            back,
        })
    }

    pub fn get(&self, key: Handle<Tag, MAX>) -> Option<&T> {
        match self.rows.get(key.index().into_usize())? {
            Row::Active(live) if live.epoch == key.generation() => Some(&live.value),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, key: Handle<Tag, MAX>) -> Option<Active<'_, T, P, MAX>> {
        match self.rows.get_mut(key.index().into_usize())? {
            Row::Active(live) if live.epoch == key.generation() => Some(Active(live)),
            _ => None,
        }
    }

    pub fn remove(&mut self, key: Handle<Tag, MAX>) -> Option<(T, Retired<'_, T, P, Tag, MAX>)>
    where
        T: Copy,
    {
        let row = self.rows.get_mut(key.index().into_usize())?;
        let value = match row {
            Row::Active(live) if live.epoch == key.generation() => live.value,
            _ => return None,
        };
        *row = Row::Idle;
        Some((value, Retired { queue: self, key }))
    }
}

impl<T, P, Tag, const MAX: u32> Available<'_, T, P, Tag, MAX> {
    pub const fn key(&self) -> Handle<Tag, MAX> {
        self.key
    }

    pub fn insert(self, value: T, phase: P) -> Option<Handle<Tag, MAX>> {
        *self.chain = match *self.row {
            Row::Next(front) => Some(Chain {
                front,
                back: self.back,
            }),
            _ => None,
        };
        *self.row = Row::Active(Live {
            epoch: self.key.generation(),
            value,
            phase,
        });
        Some(self.chain.as_ref()?.front)
    }
}

impl<T, P, const MAX: u32> Active<'_, T, P, MAX> {
    pub const fn value(&self) -> &T {
        &self.0.value
    }

    pub const fn phase(&self) -> &P {
        &self.0.phase
    }

    pub fn update(self, value: T, phase: P) {
        self.0.value = value;
        self.0.phase = phase;
    }
}

impl<T, P, Tag, const MAX: u32> Retired<'_, T, P, Tag, MAX> {
    pub fn requeue(self) -> Option<Handle<Tag, MAX>> {
        let epoch = self.key.generation().checked_add(1)?;
        let back = self.key.index();
        let front = key::Handle::from_index(back, epoch);
        if let Some(chain) = &mut self.queue.chain {
            let last = unsafe { self.queue.rows.get_unchecked_mut(chain.back.into_usize()) };
            *last = Row::Next(front);
            chain.back = back;
        } else {
            self.queue.chain = Some(Chain { front, back });
        }
        Some(front)
    }
}
