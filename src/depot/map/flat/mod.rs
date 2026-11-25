use std::{marker, mem};

use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::{map, raw::Count},
};

pub mod errors;

pub type Entry<'a, V, C = map::Plan> =
    map::Entry<map::Found<&'a mut Table<V, C>>, map::Vacancy<&'a mut Table<V, C>, u64>>;

pub struct Table<V, C: Count = map::Plan> {
    pub(in crate::depot::map::flat) table: map::raw::Table<V>,
    pub(in crate::depot::map::flat) len: u32,
    pub(in crate::depot::map::flat) capacity: C,
    thread: marker::PhantomData<ThreadBound>,
}

impl<V, C: Count> Table<V, C> {
    /// Consumes one retained logical admission without comparing existing values.
    /// The original context is returned after its capacity has been used.
    pub fn insert<D>(
        source: crate::depot::raw::Proof<(&mut Self, D), raw::Available>,
        hash: u64,
        value: V,
    ) -> (&mut V, D) {
        let (table, context) = source.into_inner();
        // SAFETY: the consumed admission retains logical and directory capacity.
        let bucket = unsafe { table.table.vacant(hash) };
        let entry = map::Vacancy {
            owner: table,
            bucket,
            phase: hash,
        };
        (entry.insert(value), context)
    }

    pub fn admit<D>(
        source: crate::depot::raw::Proof<(&mut Self, D), raw::Available>,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> (Entry<'_, V, C>, D) {
        let (table, context) = source.into_inner();
        // SAFETY: the consumed admission retains logical and directory capacity.
        let entry = match unsafe { map::raw::spare(table, hash, matches) } {
            Ok(entry) => map::Entry::Vacant(entry),
            Err(entry) => map::Entry::Occupied(entry),
        };
        (entry, context)
    }

    pub fn member<D, F: Fn(&V) -> bool>(
        source: crate::depot::raw::Proof<(&mut Self, D, u64, F), raw::Member>,
    ) -> (map::Found<&mut Self>, D) {
        let (table, context, hash, matches) = source.into_inner();
        // SAFETY: the same consumed proof binds this directory, hash, matcher and live context.
        let bucket = unsafe {
            map::raw::member(&table.table, hash, |bucket| {
                matches(table.table.payload(&bucket))
            })
        };
        (
            map::Found {
                owner: table,
                bucket,
            },
            context,
        )
    }

    pub fn try_new(capacity: C) -> Result<Self, alloc::Error> {
        const { assert!(C::MAX as usize <= map::Plan::MAX.get()) };
        let layout = map::raw::Layout::try_plan(map::Plan {
            capacity: capacity.count(),
        })?;
        let table = map::raw::Table::try_new(layout)?;
        Ok(Self {
            table,
            len: 0,
            capacity,
            thread: marker::PhantomData,
        })
    }

    pub fn get(&self, hash: u64, matches: impl Fn(&V) -> bool) -> Option<&V> {
        map::raw::find(self, hash, matches)
    }

    pub fn get_mut(&mut self, hash: u64, matches: impl Fn(&V) -> bool) -> Option<&mut V> {
        Some(self.occupied(hash, matches)?.into_mut())
    }

    pub fn entry(
        &mut self,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> Result<Entry<'_, V, C>, map::Vacancy<&mut Self>> {
        const { assert!(C::MIN != 0) };
        // SAFETY: C retains nonzero capacity; the directory always retains a physical vacancy.
        match unsafe { map::raw::spare(self, hash, matches) } {
            Err(occupied) => Ok(Entry::Occupied(occupied)),
            Ok(vacant) => map::Vacancy::new(vacant.with_phase(()), hash).map(Entry::Vacant),
        }
    }

    pub fn try_entry(
        &mut self,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> Option<Entry<'_, V, C>> {
        match map::raw::entry(self, hash, matches) {
            map::Entry::Occupied(occupied) => Some(Entry::Occupied(occupied)),
            map::Entry::Vacant(vacant) => vacant.map(Entry::Vacant),
        }
    }

    pub fn occupied(
        &mut self,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> Option<map::Found<&mut Table<V, C>>> {
        map::raw::find(self, hash, matches)
    }

    pub fn try_insert(
        &mut self,
        hash: u64,
        value: V,
        matches: impl Fn(&V) -> bool,
    ) -> Result<(), errors::Insert<V>> {
        match map::raw::reserve(self, hash, matches) {
            map::Entry::Occupied(()) => Err(errors::Insert::Occupied(value)),
            map::Entry::Vacant(None) => Err(errors::Insert::Full(value)),
            map::Entry::Vacant(Some(vacant)) => {
                vacant.insert(value);
                Ok(())
            }
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub fn remove(&mut self, hash: u64, matches: impl Fn(&V) -> bool) -> Option<V> {
        Some(self.occupied(hash, matches)?.remove())
    }

    pub fn retire(&mut self, hash: u64, matches: impl Fn(&V) -> bool) {
        if let Some(occupied) = self.occupied(hash, matches) {
            occupied.discard();
        }
    }

    pub fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.table.values()
    }

    fn remove_at(&mut self, bucket: map::raw::Occupied) -> V {
        self.len -= 1;
        // SAFETY: both callers consume this exact occupied bucket and exclusive owner.
        unsafe { map::raw::Hole::remove(self, bucket) }
    }

    pub fn clear(&mut self) {
        if self.is_empty() {
            return;
        }
        self.table.clear();
        self.len = 0;
    }
}

// SAFETY: logical capacity is at most half the nonempty directory's bucket count.
unsafe impl<'a, V, C: Count> map::raw::Query for &'a Table<V, C> {
    const SPARE: bool = true;
    const NONEMPTY: bool = C::MIN != 0;

    type Payload = V;
    type Value = V;
    type Occupied = &'a V;

    fn table(&self) -> &map::raw::Table<V> {
        &self.table
    }

    fn value(entry: map::Found<&Self>) -> &V {
        entry.payload()
    }

    fn occupied(entry: map::Found<Self>) -> Self::Occupied {
        let (owner, bucket) = entry.into_parts();
        unsafe { owner.table.payload(&bucket) }
    }
}

// SAFETY: vacancy admission bounds live payloads by the same logical capacity.
unsafe impl<'a, V, C: Count> map::raw::Query for &'a mut Table<V, C> {
    const SPARE: bool = true;
    const NONEMPTY: bool = C::MIN != 0;

    type Payload = V;
    type Value = V;
    type Occupied = map::Found<&'a mut Table<V, C>>;

    fn table(&self) -> &map::raw::Table<V> {
        &self.table
    }

    fn value(entry: map::Found<&Self>) -> &V {
        entry.payload()
    }

    fn occupied(entry: map::Found<Self>) -> Self::Occupied {
        entry
    }
}

unsafe impl<'a, V, C: Count> map::raw::Insertion for &'a mut Table<V, C> {
    type Vacant = map::Vacancy<&'a mut Table<V, C>, u64>;

    fn vacant(entry: map::Vacancy<Self>, hash: u64) -> Option<Self::Vacant> {
        Self::Vacant::new(entry, hash).ok()
    }
}

impl<V, C: Count> Drop for Table<V, C> {
    fn drop(&mut self) {
        // SAFETY: construction admitted this exact immutable count and payload recipe.
        let layout = unsafe {
            map::raw::Layout::<V>::restore(map::Plan {
                capacity: self.capacity.count(),
            })
        };
        let pointer = self.table.base();
        if mem::needs_drop::<V>() {
            self.clear();
        }
        unsafe { layout.bundle().deallocate(pointer) };
    }
}

const _: () = {
    assert!(mem::size_of::<Table<()>>() == 5 * mem::size_of::<usize>());
    assert!(mem::align_of::<Table<()>>() == mem::align_of::<usize>());
    assert!(mem::size_of::<Option<Table<()>>>() == mem::size_of::<Table<()>>());
    assert!(mem::size_of::<map::Found<&mut Table<u64>>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<map::Vacancy<&mut Table<u64>, u64>>() == 3 * mem::size_of::<usize>());
};

impl<'a, V, C: Count> map::Found<&'a mut Table<V, C>> {
    pub fn replace(self, hash: u64, value: V) -> &'a mut V {
        let (map, bucket) = self.into_parts();
        drop(map.remove_at(bucket));
        // SAFETY: removal leaves one spare logical entry in this same exclusive table.
        let source = unsafe { crate::depot::raw::Proof::new((map, ())) };
        Table::insert(source, hash, value).0
    }

    pub fn into_mut(self) -> &'a mut V {
        let (map, bucket) = self.into_parts();
        // SAFETY: the consumed capability retains this initialized payload's original exclusive loan.
        unsafe { map.table.payload_mut(&bucket) }
    }
}

impl<V, C: Count> map::Found<&mut Table<V, C>> {
    pub fn get(&self) -> &V {
        self.read().payload()
    }

    pub fn get_mut(&mut self) -> &mut V {
        self.reborrow().into_mut()
    }

    pub fn remove(self) -> V {
        let (map, bucket) = self.into_parts();
        map.remove_at(bucket)
    }

    pub fn discard(self) {
        drop(self.remove());
    }
}

impl<'a, V, C: Count> map::Vacancy<&'a mut Table<V, C>, u64> {
    pub(in crate::depot::map::flat) fn new(
        entry: map::Vacancy<&'a mut Table<V, C>>,
        hash: u64,
    ) -> Result<Self, map::Vacancy<&'a mut Table<V, C>>> {
        let map = entry.source();
        if map.len as usize >= map.capacity.count().get() {
            return Err(entry);
        }
        Ok(entry.with_phase(hash))
    }

    pub fn insert(self, value: V) -> &'a mut V {
        let (map, bucket, hash) = self.into_parts();
        // SAFETY: this capability owns the same vacant bucket through insertion.
        let value = unsafe { map.table.insert(bucket, hash, value) };
        map.len += 1;
        value
    }
}

impl<'a, V, C: Count> map::Vacancy<&'a mut Table<V, C>> {
    pub fn minimum<K: Ord + ?Sized>(self) -> map::Found<&'a mut Table<V, C>>
    where
        V: std::borrow::Borrow<K>,
    {
        let (owner, _, ()) = self.into_parts();
        // SAFETY: this full-phase capability retains a nonempty directory and
        // len == capacity > 0 under the same exclusive table loan.
        let bucket = unsafe { owner.table.minimum::<K>() };
        map::Found { owner, bucket }
    }
}

pub mod raw;
