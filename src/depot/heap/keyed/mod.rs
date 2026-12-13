use std::{mem::MaybeUninit, ptr::NonNull};

use crate::{
    alloc,
    depot::{
        self,
        capacity::{Count, Physical},
        heap,
        index::Vacant,
        map::Entry,
        queue::links::Index,
    },
};

mod sealed;

pub use sealed::fair::{Fair, FairError, Pending, Priorities, Resident, State, Ticket};
pub use sealed::queues::{Queues, Selected};

type Storage<K, P, R, X, C, const D: bool> =
    alloc::raw::Block<heap::raw::Capacity<(K, P), u32, R, C, D>, u32, X>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<K> {
    OutOfRange { key: K, capacity: usize },
    Conflict { requested: K, current: K },
}

type Selection<'a, K, P, R, X, C, const D: bool, const A: bool> =
    Entry<Row<'a, K, P, R, X, u32, C, D, A>, Row<'a, K, P, R, X, (), C, D, A>>;

pub struct Minimum<'a, K, P, R, X, C: alloc::raw::Extent = Count, const D: bool = true>(
    &'a mut Storage<K, P, R, X, C, D>,
);

/// The first occupied row and its priority at selection.
pub struct Head<
    'a,
    K,
    P,
    R,
    X,
    C: alloc::raw::Extent = Count,
    const D: bool = true,
    const A: bool = false,
> {
    pub row: Row<'a, K, P, R, X, u32, C, D, A>,
    pub priority: P,
}

pub struct Row<
    'a,
    K,
    P,
    R,
    X,
    I,
    C: alloc::raw::Extent = Count,
    const D: bool = true,
    const A: bool = false,
> {
    block: &'a mut Storage<K, P, R, X, C, D>,
    key: K,
    index: I,
}

type Lane<'a, K, P, L, I> =
    Row<'a, K, P, MaybeUninit<L>, NonNull<MaybeUninit<L>>, I, Count, true, true>;

/// A fixed heap addressed by key, with optional physical tie breaking.
pub struct Table<
    K,
    P,
    R = (),
    X = (),
    C: alloc::raw::Extent = Count,
    const D: bool = true,
    const A: bool = false,
> {
    block: Storage<K, P, R, X, C, D>,
}

type Lanes<K, P, L> = Table<K, P, MaybeUninit<L>, NonNull<MaybeUninit<L>>, Count, true, true>;

impl<K: depot::raw::Address, P: Ord, C: alloc::raw::Extent, const D: bool>
    Table<K, P, (), (), C, D>
{
    pub fn try_new(capacity: C) -> Result<Self, heap::Error<C>> {
        Ok(Self {
            block: heap::raw::Capacity::try_new(capacity)?.allocate()?,
        })
    }
}

impl<K: depot::raw::Address, P: Ord, R: Copy> Table<K, P, R, NonNull<R>> {
    pub fn repeat(capacity: Count, value: R) -> Result<Self, heap::Error> {
        Ok(Self {
            block: heap::raw::Capacity::try_new(capacity)?.repeat(value)?,
        })
    }
}

impl<K: depot::raw::Address, P: Ord, L: Copy> Lanes<K, P, L> {
    pub fn try_lanes(capacity: Count) -> Result<Self, heap::Error> {
        Ok(Self {
            block: heap::raw::Capacity::try_new(capacity)?.repeat(MaybeUninit::uninit())?,
        })
    }
}

impl<K: depot::raw::Address, P: Ord, R, X, C: alloc::raw::Extent, const D: bool, const A: bool>
    Table<K, P, R, X, C, D, A>
{
    fn row<I>(&mut self, key: K, index: I) -> Row<'_, K, P, R, X, I, C, D, A> {
        Row {
            block: &mut self.block,
            key,
            index,
        }
    }

    pub fn try_entry(&mut self, key: K) -> Result<Selection<'_, K, P, R, X, C, D, A>, Error<K>> {
        Row::select::<false>(&mut self.block, key)
    }

    pub fn first_ref(&self) -> Option<&(K, P)> {
        sealed::first(&self.block)
    }

    pub fn first(&self) -> Option<(K, P)>
    where
        P: Copy,
    {
        self.first_ref().copied()
    }

    pub fn first_mut(&mut self) -> Option<Head<'_, K, P, R, X, C, D, A>>
    where
        P: Copy,
    {
        let (key, priority) = self.first()?;
        Some(Head {
            row: self.row(key, 0),
            priority,
        })
    }

    pub fn minimum(&mut self) -> Option<Minimum<'_, K, P, R, X, C, D>> {
        if self.is_empty() {
            return None;
        }
        Some(Minimum(&mut self.block))
    }

    pub fn len(&self) -> usize {
        self.block.state as usize
    }

    pub fn is_empty(&self) -> bool {
        self.block.state == 0
    }
}

impl<P: Ord, R, X> Table<Index, P, R, X> {
    pub fn entry(
        proof: depot::raw::Proof<(&mut Self, Index), Physical>,
    ) -> Selection<'_, Index, P, R, X, Count, true, false> {
        let (table, key) = proof.into_inner();
        match sealed::position(table, key) {
            u32::MAX => Entry::Vacant(table.row(key, ())),
            index => Entry::Occupied(table.row(key, index)),
        }
    }

    pub fn vacant(
        proof: depot::raw::Proof<(&mut Self, Index), Vacant<Physical>>,
    ) -> Row<'_, Index, P, R, X, ()> {
        let (table, key) = proof.into_inner();
        table.row(key, ())
    }
}

impl<K, P, R, X, C: alloc::raw::Extent, const D: bool, const A: bool> Drop
    for Table<K, P, R, X, C, D, A>
{
    fn drop(&mut self) {
        sealed::retire(&mut self.block);
    }
}

impl<K: depot::raw::Address, P: Ord, R, X, C: alloc::raw::Extent, const D: bool>
    Minimum<'_, K, P, R, X, C, D>
{
    pub fn priority(&self) -> &P {
        &sealed::member(self.0, 0).1
    }

    pub fn remove(self) -> (K, P) {
        // SAFETY: consuming the root loan retires that initialized position.
        sealed::remove(self.0, 0)
    }
}

impl<'a, K: depot::raw::Address, P, R, I, C: alloc::raw::Extent, const D: bool>
    Row<'a, K, P, R, NonNull<R>, I, C, D>
{
    pub fn resident(&mut self) -> &mut R {
        sealed::resident(self.block, self.key)
    }

    pub fn into_inner(self) -> &'a mut R {
        // SAFETY: the consumed row owns the same admitted resident plane.
        sealed::resident(self.block, self.key)
    }
}

impl<'a, K: depot::raw::Address, P: Ord, R, X, C: alloc::raw::Extent, const D: bool>
    Row<'a, K, P, R, X, (), C, D>
{
    pub fn insert(self, value: P) -> Row<'a, K, P, R, X, u32, C, D> {
        let index = sealed::insert(self.block, self.key, value);
        Row {
            block: self.block,
            key: self.key,
            index,
        }
    }
}

impl<'a, K: depot::raw::Address, P: Ord, R, X, C: alloc::raw::Extent, const D: bool, const A: bool>
    Row<'a, K, P, R, X, u32, C, D, A>
{
    fn select<const STALE: bool>(
        block: &'a mut Storage<K, P, R, X, C, D>,
        key: K,
    ) -> Result<Selection<'a, K, P, R, X, C, D, A>, Error<K>> {
        let reverse = block.tail();
        let Some(&index) = reverse.get(key.index()) else {
            return Err(Error::OutOfRange {
                key,
                capacity: reverse.len(),
            });
        };
        let live = if STALE {
            index < block.state
        } else {
            index != u32::MAX
        };
        if live {
            let current = &sealed::member(block, index).0;
            if current == &key {
                return Ok(Entry::Occupied(Row { block, key, index }));
            }
            if !STALE {
                return Err(Error::Conflict {
                    requested: key,
                    current: *current,
                });
            }
        }
        Ok(Entry::Vacant(Row {
            block,
            key,
            index: (),
        }))
    }

    fn update(self, value: P) -> &'a mut Storage<K, P, R, X, C, D> {
        sealed::replace::<false, _, _, _, _, _, D>(self.block, self.index, (self.key, value));
        self.block
    }

    pub fn key(&self) -> K {
        self.key
    }

    pub fn value(&self) -> P
    where
        P: Copy,
    {
        sealed::member(self.block, self.index).1
    }

    pub fn replace(self, value: P) -> u32 {
        let index = self.index;
        self.update(value);
        index
    }

    pub fn decrease(self, value: P) {
        sealed::replace::<true, _, _, _, _, _, D>(self.block, self.index, (self.key, value));
    }

    pub fn remove(self) -> u32 {
        // SAFETY: the consumed row removes its initialized member exactly once.
        sealed::remove(self.block, self.index);
        self.index
    }

    /// Returns the dense position the member occupied before this mutation.
    pub fn commit(self, next: Option<P>) -> u32 {
        match next {
            Some(value) => self.replace(value),
            None => self.remove(),
        }
    }
}

impl<'a, K: depot::raw::Address, P: Ord, L: Copy> Lane<'a, K, P, L, ()> {
    pub fn insert_with(self, priority: P, resident: L) -> &'a mut L {
        sealed::resident(self.block, self.key).write(resident);
        sealed::insert(self.block, self.key, priority);
        sealed::lane(self.block, self.key)
    }
}

impl<'a, K: depot::raw::Address, P: Ord, L: Copy> Lane<'a, K, P, L, u32> {
    pub fn lane(&mut self) -> &mut L {
        sealed::lane(self.block, self.key)
    }

    pub fn reset(self, priority: P) -> &'a mut L {
        let key = self.key;
        sealed::lane(self.update(priority), key)
    }
}
