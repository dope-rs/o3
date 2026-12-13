use std::{marker::PhantomData, mem, num::NonZero};

use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::capacity::Full,
    depot::map::{
        Entry, Plan,
        keyed::{
            Cell, Cells, Fixed, HasSlot, Key, Probe, Store, Uneven,
            sealed::cells::{At, Spot},
        },
    },
};

pub struct Table<V, S: Store<Option<V>>> {
    len: u32,
    limit: S::Limit,
    cells: Cells<S>,
    value: PhantomData<(V, ThreadBound)>,
}

pub trait Account {
    fn count_mut(&mut self) -> Option<&mut u32>;

    fn is_direct(&self) -> bool {
        false
    }
}

impl Account for () {
    fn count_mut(&mut self) -> Option<&mut u32> {
        None
    }
}

impl Account for &mut u32 {
    fn count_mut(&mut self) -> Option<&mut u32> {
        Some(self)
    }
}

pub struct Occupied<'a, V, L = &'a mut u32> {
    pub(in crate::depot::map::keyed) len: L,
    pub(in crate::depot::map::keyed) held: Spot<'a, V, V>,
}

pub struct Vacant<'a, V, Q, L = &'a mut u32> {
    pub(in crate::depot::map::keyed) len: L,
    pub(in crate::depot::map::keyed) free: Spot<'a, V, Option<V>>,
    pub(in crate::depot::map::keyed) key: Q,
}

pub struct Gap<'a, V, Q> {
    cell: &'a mut Option<V>,
    key: Q,
    bound: PhantomData<ThreadBound>,
}

const _: () = {
    assert!(size_of::<Gap<usize, usize>>() == 2 * size_of::<usize>());
    assert!(size_of::<<[Option<u32>; 4] as Store<Option<u32>>>::Limit>() == 0);
    assert!(
        size_of::<Table<u32, [Option<u32>; 4]>>()
            == size_of::<u32>() + size_of::<[Option<u32>; 4]>()
    );
    assert!(
        size_of::<Table<u32, &mut [Option<u32>]>>()
            == size_of::<&mut [Option<u32>]>() + size_of::<usize>()
    );
    assert!(
        size_of::<Table<u32, Box<[Option<u32>]>>>()
            == size_of::<Box<[Option<u32>]>>() + size_of::<u64>()
    );
};

impl<'a, V> Occupied<'a, V, ()> {
    fn counted(self, len: &'a mut u32) -> Occupied<'a, V> {
        Occupied {
            len,
            held: self.held,
        }
    }
}

impl<'a, V, Q> From<Vacant<'a, V, Q, ()>> for Gap<'a, V, Q> {
    fn from(place: Vacant<'a, V, Q, ()>) -> Self {
        Self {
            cell: place.free.into_cell(),
            key: place.key,
            bound: PhantomData,
        }
    }
}

impl<'a, V, Q> Vacant<'a, V, Q, ()> {
    fn counted(self, len: &'a mut u32) -> Vacant<'a, V, Q> {
        Vacant {
            len,
            free: self.free,
            key: self.key,
        }
    }
}

impl<V: Cell> Table<V, Box<[Option<V>]>> {
    pub fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        Ok(from_cells(Cells::try_new(plan)?, plan.capacity().raw()))
    }
}

impl<V: Cell, const ITEMS: usize> Table<V, Fixed<Option<V>, ITEMS, true>> {
    pub fn try_fixed() -> Result<Self, alloc::Error> {
        Ok(from_cells(
            Cells {
                rows: Fixed::try_new()?,
            },
            (),
        ))
    }
}

impl<V: Cell, const N: usize> Table<V, [Option<V>; N]> {
    pub const fn new() -> Self {
        from_cells(Cells::new(), ())
    }
}

impl<V: Cell, const N: usize> Default for Table<V, [Option<V>; N]> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'s, V: Cell> Table<V, &'s mut [Option<V>]> {
    pub fn over(rows: &'s mut [Option<V>]) -> Result<Self, Uneven> {
        Ok(from_cells(Cells::over(rows)?, ()))
    }
}

impl<V: Cell, S: Store<Option<V>>> Table<V, S> {
    pub fn get<Q: Probe<V>>(&self, key: Q) -> Option<&V> {
        self.cells.get(key)
    }

    pub fn get_mut<Q: Probe<V>>(&mut self, key: Q) -> Option<&mut V> {
        self.cells.occupied(key).map(Occupied::detach)
    }

    pub fn occupied<Q: Probe<V>>(&mut self, key: Q) -> Option<Occupied<'_, V>> {
        let found = self.cells.occupied(key)?;
        Some(found.counted(&mut self.len))
    }

    pub fn entry<Q: Key<V>>(
        &mut self,
        key: Q,
    ) -> Result<Entry<Occupied<'_, V>, Vacant<'_, V, Q>>, Full> {
        let count = self.cells.count();
        match self.cells.entry(key) {
            Entry::Occupied(found) => Ok(Entry::Occupied(found.counted(&mut self.len))),
            Entry::Vacant(place) if self.len < S::limit(self.limit, count) => {
                Ok(Entry::Vacant(place.counted(&mut self.len)))
            }
            Entry::Vacant(_) => Err(Full),
        }
    }

    pub fn remove<Q: Probe<V>>(&mut self, key: Q) -> Option<V> {
        Some(self.occupied(key)?.into_inner())
    }

    pub(in crate::depot::map::keyed) fn by_slot(
        &mut self,
        slot: NonZero<u32>,
    ) -> Option<Occupied<'_, V>>
    where
        V: HasSlot,
    {
        Some(Occupied {
            held: self.cells.wide().by_slot(slot)?,
            len: &mut self.len,
        })
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.cells.values()
    }

    pub fn clear(&mut self) {
        if self.len != 0 {
            self.cells.clear();
            self.len = 0;
        }
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn limit(&self) -> usize {
        S::limit(self.limit, self.cells.count()) as usize
    }
}

impl<'a, V, L> Occupied<'a, V, L> {
    pub fn get(&self) -> &V {
        self.held.as_ref()
    }

    pub fn get_mut(&mut self) -> &mut V {
        self.held.get_mut()
    }

    pub fn detach(self) -> &'a mut V {
        self.held.detach()
    }
}

impl<V: Cell, L: Account> Occupied<'_, V, L> {
    fn release(&mut self) {
        if let Some(count) = self.len.count_mut() {
            *count -= 1;
        }
    }

    pub fn into_inner(mut self) -> V {
        self.release();
        if !self.len.is_direct() {
            self.held.close().0
        } else {
            self.held.take().0
        }
    }

    pub fn clear(mut self) {
        self.release();
        let (lane, hole) = self.held.wipe();
        if !self.len.is_direct() {
            lane.mend(hole);
        }
    }
}

impl<V, Q: Key<V>, L> Vacant<'_, V, Q, L> {
    pub fn key(&self) -> Q {
        self.key
    }
}

impl<'a, V, Q: Key<V>> Gap<'a, V, Q> {
    pub fn key(&self) -> Q {
        self.key
    }

    pub fn insert(self, rest: Q::Rest) -> &'a mut V {
        self.cell.insert(self.key.make(rest))
    }
}

impl<'a, V, Q: Key<V>, L: Account> Vacant<'a, V, Q, L> {
    pub fn insert(mut self, rest: Q::Rest) -> Occupied<'a, V, L> {
        if let Some(count) = self.len.count_mut() {
            *count += 1;
        }
        Occupied {
            len: self.len,
            held: self.free.fill(self.key.make(rest)),
        }
    }
}

impl<V: Cell, S: Store<Option<V>>> Table<V, S> {
    pub(in crate::depot::map::keyed) fn seat(&mut self, at: At, cell: V) {
        self.len += 1;
        mem::forget(self.cells.wide().cell(at).replace(cell));
    }
}

const fn from_cells<V, S: Store<Option<V>>>(cells: Cells<S>, limit: S::Limit) -> Table<V, S> {
    Table {
        len: 0,
        limit,
        cells,
        value: PhantomData,
    }
}
