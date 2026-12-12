use std::{marker::PhantomData, mem};

use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::map::{
        Entry, Plan,
        keyed::{
            Cell, Cells, Full, Kept, Key, Probe, Store, Uneven,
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

pub struct Occupied<'a, V, L = &'a mut u32> {
    pub(in crate::depot::map::keyed) len: L,
    pub(in crate::depot::map::keyed) held: Spot<'a, V, V>,
}

pub struct Vacant<'a, V, Q, L = &'a mut u32> {
    pub(in crate::depot::map::keyed) len: L,
    pub(in crate::depot::map::keyed) free: Spot<'a, V, Option<V>>,
    pub(in crate::depot::map::keyed) key: Q,
}

const _: () = {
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
        Ok(Self {
            len: 0,
            limit: plan.capacity().raw(),
            cells: Cells::try_new(plan)?,
            value: PhantomData,
        })
    }
}

impl<V: Cell, const N: usize> Table<V, [Option<V>; N]> {
    pub const fn new() -> Self {
        Self {
            len: 0,
            limit: (),
            cells: Cells::new(),
            value: PhantomData,
        }
    }
}

impl<V: Cell, const N: usize> Default for Table<V, [Option<V>; N]> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'s, V: Cell> Table<V, &'s mut [Option<V>]> {
    pub fn over(rows: &'s mut [Option<V>]) -> Result<Self, Uneven> {
        Ok(Self {
            len: 0,
            limit: (),
            cells: Cells::over(rows)?,
            value: PhantomData,
        })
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
            Entry::Vacant(place) if self.len < self.limit.limit(count) => {
                Ok(Entry::Vacant(place.counted(&mut self.len)))
            }
            Entry::Vacant(_) => Err(Full),
        }
    }

    pub fn remove<Q: Probe<V>>(&mut self, key: Q) -> Option<V> {
        Some(self.occupied(key)?.into_inner())
    }

    pub(in crate::depot::map::keyed) fn locate<Q: Probe<V>>(&mut self, key: Q) -> Occupied<'_, V> {
        self.cells.locate(key).counted(&mut self.len)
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
        self.limit.limit(self.cells.count()) as usize
    }
}

impl<'a, V, L> Occupied<'a, V, L> {
    pub fn get(&self) -> &V {
        self.held.get()
    }

    pub fn get_mut(&mut self) -> &mut V {
        self.held.get_mut()
    }

    pub fn detach(self) -> &'a mut V {
        self.held.detach()
    }
}

impl<V: Cell> Occupied<'_, V, ()> {
    pub fn into_inner(self) -> V {
        self.held.close().0
    }

    pub fn clear(self) {
        let (lane, hole) = self.held.wipe();
        lane.mend(hole);
    }
}

impl<V: Cell> Occupied<'_, V> {
    pub fn into_inner(self) -> V {
        *self.len -= 1;
        self.held.close().0
    }

    pub fn clear(self) {
        *self.len -= 1;
        let (lane, hole) = self.held.wipe();
        lane.mend(hole);
    }
}

impl<V, Q: Key<V>, L> Vacant<'_, V, Q, L> {
    pub fn key(&self) -> Q {
        self.key
    }
}

impl<'a, V, Q: Key<V>> Vacant<'a, V, Q, ()> {
    pub fn insert(self, rest: Q::Rest) -> Occupied<'a, V, ()> {
        Occupied {
            len: (),
            held: self.free.fill(self.key.make(rest)),
        }
    }
}

impl<'a, V, Q: Key<V>> Vacant<'a, V, Q> {
    pub fn insert(self, rest: Q::Rest) -> Occupied<'a, V> {
        *self.len += 1;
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
