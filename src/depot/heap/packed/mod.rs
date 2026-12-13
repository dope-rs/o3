use std::{mem::MaybeUninit, num::NonZero};

use crate::{
    alloc::{self, tail},
    depot::{
        capacity, map,
        map::keyed::{self, spool::Tie},
    },
};

mod sealed;

use sealed::entries;
pub use sealed::entries::{Rows, Vacant};

const NONE: u32 = u32::MAX;
const HIDDEN: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Capacity(capacity::Error),
    Plane {
        offset: usize,
        capacity: usize,
        width: usize,
    },
    Length {
        len: usize,
    },
    Overflow(alloc::Overflow),
}

#[derive(Clone, Copy)]
struct Layout {
    capacity: u32,
    words: [u32; 9],
    wide: [u32; 3],
    seats: NonZero<usize>,
}

struct Cursor(usize);

impl Cursor {
    fn plane(&mut self, capacity: usize, width: usize) -> Result<u32, Error> {
        let failed = Error::Plane {
            offset: self.0,
            capacity,
            width,
        };
        let start = capacity::Count::try_count(self.0, failed)?;
        let bytes = capacity.checked_mul(width).ok_or(failed)?;
        self.0 = self.0.checked_add(bytes).ok_or(failed)?;
        Ok(start.raw())
    }

    fn planes<T>(&mut self, offsets: &mut [u32], count: usize) -> Result<(), Error> {
        for offset in offsets {
            *offset = self.plane(count, size_of::<T>())?;
        }
        Ok(())
    }
}

struct State<H> {
    layout: Layout,
    _state: H,
    len: u32,
    free: u32,
    queues: entries::Queues,
}

struct Header<H, K> {
    inner: State<H>,
    _align: [Option<Tie<K>>; 0],
}

pub struct Plan<K: Copy, H = ()> {
    layout: Layout,
    allocation: tail::Plan<Header<H, K>, u8>,
}

impl<K: Copy, H> Clone for Plan<K, H> {
    fn clone(&self) -> Self {
        Self {
            layout: self.layout,
            allocation: self.allocation,
        }
    }
}

impl<K: Copy, H> Plan<K, H> {
    pub fn try_new(capacity: usize) -> Result<Self, Error> {
        let count = capacity::Count::try_from(capacity).map_err(Error::Capacity)?;
        let mut rows = Cursor(0);
        let mut words = [0; 9];
        let mut wide = [0; 3];
        rows.planes::<u32>(&mut words[..6], capacity)?;
        rows.planes::<u64>(&mut wide, capacity)?;
        rows.planes::<u32>(&mut words[6..], capacity)?;
        let layout = Layout {
            capacity: count.raw(),
            words,
            wide,
            seats: NonZero::new(map::Plan::new(capacity).map_err(Error::Capacity)?.buckets())
                .unwrap_or(NonZero::<usize>::MIN),
        };
        let mut whole = Cursor(0);
        whole.plane(layout.seats.get(), size_of::<Option<Tie<K>>>())?;
        whole.plane(rows.0, size_of::<u8>())?;
        let len = whole.0;
        capacity::Count::try_count(len, Error::Length { len })?;
        Ok(Self {
            layout,
            allocation: tail::Plan::try_new(len).map_err(Error::Overflow)?,
        })
    }

    pub fn allocate(self, state: H) -> Result<Store<K, H>, alloc::Error> {
        let free = if self.layout.capacity == 0 { NONE } else { 0 };
        let inner = State {
            layout: self.layout,
            _state: state,
            len: 0,
            free,
            queues: entries::Queues::new(free),
        };
        let mut store = Store {
            bytes: self
                .allocation
                .try_allocate()?
                .init(Header { inner, _align: [] }),
        };
        entries::initialize(&mut store);
        Ok(store)
    }
}

pub struct Store<K: Copy, H = ()> {
    bytes: tail::raw::Block<Header<H, K>, MaybeUninit<u8>>,
}

impl<K: Copy, H> Store<K, H> {
    pub fn minimum(&self) -> Option<u64> {
        entries::minimum(&self.bytes)
    }

    pub fn rows(&mut self) -> Rows<'_, H> {
        entries::rows(&mut self.bytes)
    }

    pub fn deferred(&mut self, index: u32, id: u64) -> Option<Pending<'_>> {
        entries::deferred(&mut self.bytes, index, id)
    }
}

impl<K: Copy + Eq + keyed::Cell, H> Store<K, H> {
    pub fn vacant(&mut self, key: K) -> Option<Vacant<'_, K, H>> {
        entries::vacant(&mut self.bytes, key)
    }

    pub fn pop(&mut self, key: K) -> Option<(u64, Rows<'_, H>)> {
        entries::withdraw::<false, _, _>(&mut self.bytes, key)
    }

    pub fn cancel(&mut self, key: K) {
        entries::withdraw::<true, _, _>(&mut self.bytes, key);
    }
}

pub struct Pending<'a>(&'a mut [u8; 4]);

impl Pending<'_> {
    pub fn publish(self) {
        *self.0 = (u32::from_ne_bytes(*self.0) & !HIDDEN).to_ne_bytes();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Counts {
    Linked(NonZero<u32>),
    Idle(u32),
}

const _: () = {
    let word = size_of::<usize>();
    assert!(size_of::<Store<u64>>() == word);
    assert!(size_of::<Option<Store<u64>>>() == word);
    assert!(size_of::<Rows<'_>>() == 2 * word);
    assert!(size_of::<Vacant<'_, u64>>() == 5 * word);
};
