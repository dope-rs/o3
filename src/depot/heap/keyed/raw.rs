use std::ptr::NonNull;

use crate::{
    alloc,
    depot::{
        self,
        capacity::{self, Count},
        heap,
        heap::keyed::Error,
        map::Entry,
    },
};

type Storage<K, P, R, X> =
    alloc::raw::Block<heap::raw::Capacity<(K, P), u32, R, Count, true>, u32, X>;

/// A fixed heap addressed by an external key and ordered by priority, then physical index.
pub struct Table<K, P, R = (), X = ()> {
    block: Storage<K, P, R, X>,
}

pub struct Minimum<'a, K, P, R, X>(&'a mut Storage<K, P, R, X>);

/// The first occupied row and its priority at selection.
pub struct Head<'a, K, P, R, X> {
    pub row: Row<'a, K, P, R, X, u32>,
    pub priority: P,
}

pub struct Row<'a, K, P, R, X, I> {
    block: &'a mut Storage<K, P, R, X>,
    key: K,
    index: I,
}

type Selection<'a, K, P, R, X, I> = Entry<Row<'a, K, P, R, X, u32>, Row<'a, K, P, R, X, I>>;

impl<K: depot::raw::Address, P: Copy + Ord> Table<K, P> {
    pub fn try_new(capacity: Count) -> Result<Self, heap::Error> {
        Ok(Self {
            block: heap::raw::Capacity::try_new(capacity)?.allocate()?,
        })
    }
}

impl<K: depot::raw::Address, P: Copy + Ord, R: Copy> Table<K, P, R, NonNull<R>> {
    pub fn repeat(capacity: Count, value: R) -> Result<Self, heap::Error> {
        Ok(Self {
            block: heap::raw::Capacity::try_new(capacity)?.repeat(value)?,
        })
    }
    /// # Safety
    /// The addressed member is vacant or belongs to this exact key.
    pub unsafe fn entry(
        source: depot::raw::Proof<(&mut Self, K), capacity::Physical>,
    ) -> Selection<'_, K, P, R, NonNull<R>, ()> {
        let (table, key) = source.into_inner();
        // SAFETY: the retained proof admits this physical key in this exact table.
        let index = unsafe { table.block.position(key) };
        if index == u32::MAX {
            Entry::Vacant(table.row(key, ()))
        } else {
            Entry::Occupied(table.row(key, index))
        }
    }
}

impl<K: depot::raw::Address, P: Copy + Ord, R, X> Table<K, P, R, X> {
    fn row<I>(&mut self, key: K, index: I) -> Row<'_, K, P, R, X, I> {
        Row {
            block: &mut self.block,
            key,
            index,
        }
    }

    fn member(&self, index: u32) -> Option<K> {
        // SAFETY: the reverse plane names an initialized member or the vacant sentinel.
        (index != u32::MAX).then(|| unsafe { self.block.heap_value(index as usize) }.0)
    }

    pub fn try_entry(&mut self, key: K) -> Result<Selection<'_, K, P, R, X, ()>, Error<K>> {
        let reverse = self.block.tail();
        let &index = reverse.get(key.index()).ok_or(Error::OutOfRange {
            key,
            capacity: reverse.len(),
        })?;
        match self.member(index) {
            None => Ok(Entry::Vacant(self.row(key, ()))),
            Some(current) if current == key => Ok(Entry::Occupied(self.row(key, index))),
            Some(current) => Err(Error::Conflict {
                requested: key,
                current,
            }),
        }
    }

    pub fn first(&self) -> Option<(K, P)> {
        // SAFETY: this heap exclusively maintains the dense prefix and its reverse map.
        unsafe { self.block.heap_first() }.copied()
    }

    pub fn first_mut(&mut self) -> Option<Head<'_, K, P, R, X>> {
        let (key, priority) = self.first()?;
        Some(Head {
            row: self.row(key, 0),
            priority,
        })
    }

    pub fn minimum(&mut self) -> Option<Minimum<'_, K, P, R, X>> {
        if self.is_empty() {
            return None;
        }
        Some(Minimum(&mut self.block))
    }

    pub fn len(&self) -> usize {
        self.block.state as usize
    }

    pub fn is_empty(&self) -> bool {
        heap::raw::Source::is_empty(&self.block)
    }
}

impl<K: depot::raw::Address, P: Ord, R, X> Minimum<'_, K, P, R, X> {
    pub fn priority(&self) -> &P {
        // SAFETY: the exclusive loan preserves the admitted root.
        &unsafe { self.0.heap_value(0) }.1
    }

    pub fn remove(self) -> (K, P) {
        // SAFETY: consuming the root loan retires that initialized position.
        unsafe { heap::raw::Source::remove(self.0, 0) }
    }
}

impl<'a, K: depot::raw::Address, P, R, I> Row<'a, K, P, R, NonNull<R>, I> {
    pub fn resident(&mut self) -> &mut R {
        // SAFETY: the admitted key selects this initialized resident plane.
        unsafe { self.block.resident_mut(self.key) }
    }

    pub fn into_inner(self) -> &'a mut R {
        // SAFETY: the consumed row owns the same admitted resident plane.
        unsafe { self.block.resident_mut(self.key) }
    }
}

impl<'a, K: depot::raw::Address, P: Copy + Ord, R, X> Row<'a, K, P, R, X, ()> {
    pub fn insert(self, value: P) -> Row<'a, K, P, R, X, u32> {
        // SAFETY: this admitted index has no member, leaving room for publication.
        let index = unsafe { heap::raw::Source::append(self.block, (self.key, value)) };
        Row {
            block: self.block,
            key: self.key,
            index: index as u32,
        }
    }
}

impl<'a, K: depot::raw::Address, P: Copy + Ord, R> Row<'a, K, P, R, NonNull<R>, u32> {
    pub fn reset(self, value: P) -> &'a mut R {
        let key = self.key;
        let block = if self.value() == value {
            self.block
        } else {
            self.update::<true>(value)
        };
        // SAFETY: the resident stays at its admitted physical key through heap repair.
        unsafe { block.resident_mut(key) }
    }
}

impl<'a, K: depot::raw::Address, P: Copy + Ord, R, X> Row<'a, K, P, R, X, u32> {
    pub fn key(&self) -> K {
        self.key
    }

    pub fn value(&self) -> P {
        // SAFETY: this row retains the initialized member at its dense position.
        unsafe { self.block.heap_value(self.index as usize) }.1
    }

    fn update<const UPDATE: bool>(self, value: P) -> &'a mut Storage<K, P, R, X> {
        let item = (self.key, value);
        // SAFETY: the sole row retains this live key and its current dense index.
        unsafe { heap::raw::Source::replace::<UPDATE>(self.block, self.index as usize, item) };
        self.block
    }

    pub fn replace<const UPDATE: bool>(self, value: P) -> u32 {
        let index = self.index;
        self.update::<UPDATE>(value);
        index
    }

    pub fn remove(self) -> u32 {
        // SAFETY: the consumed row removes its initialized member exactly once.
        unsafe { heap::raw::Source::remove(self.block, self.index as usize) };
        self.index
    }

    /// Returns the dense position the member occupied before this mutation.
    pub fn commit<const UPDATE: bool>(self, next: Option<P>) -> u32 {
        match next {
            Some(value) => self.replace::<UPDATE>(value),
            None => self.remove(),
        }
    }
}
