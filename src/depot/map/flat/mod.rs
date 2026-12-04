use std::{borrow::Borrow, marker, mem};

use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::{self, map},
};

pub mod errors;

pub struct Table<V, C: depot::raw::Count = map::Plan> {
    pub(in crate::depot::map::flat) table: map::raw::Table<V>,
    pub(in crate::depot::map::flat) len: u32,
    pub(in crate::depot::map::flat) capacity: C,
    thread: marker::PhantomData<ThreadBound>,
}

impl<V, C: depot::raw::Count> Table<V, C> {
    /// Consumes one retained logical admission without comparing existing values.
    /// The original context is returned after its capacity has been used.
    pub fn insert<D>(
        source: depot::raw::Proof<(&mut Self, D), Available>,
        hash: u64,
        value: V,
    ) -> (&mut V, D) {
        let (table, context) = source.into_inner();
        // SAFETY: the consumed admission retains logical and directory capacity.
        let bucket = unsafe { table.table.directory.vacant(hash) };
        let entry = map::Vacancy {
            owner: table,
            bucket,
            phase: hash,
        };
        (entry.insert(value), context)
    }

    pub fn admit<D>(
        source: depot::raw::Proof<(&mut Self, D), Available>,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> (
        map::Entry<map::Found<&mut Self>, map::Vacancy<&mut Self, u64>>,
        D,
    ) {
        let (table, context) = source.into_inner();
        // SAFETY: the consumed admission retains logical and directory capacity.
        let entry = match unsafe { map::raw::spare(table, hash, matches) } {
            Ok(entry) => map::Entry::Vacant(entry),
            Err(entry) => map::Entry::Occupied(entry),
        };
        (entry, context)
    }

    pub fn member<D, F: Fn(&V) -> bool>(
        source: depot::raw::Proof<(&mut Self, D, u64, F), Member>,
    ) -> (map::Found<&mut Self>, D) {
        let (table, context, hash, matches) = source.into_inner();
        // SAFETY: the same consumed proof binds this directory, hash, matcher and live context.
        let bucket = unsafe {
            map::raw::member(&table.table.directory, hash, |bucket| {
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
        map::raw::Query::find(self, hash, matches)
    }

    pub fn get_mut(&mut self, hash: u64, matches: impl Fn(&V) -> bool) -> Option<&mut V> {
        Some(self.occupied(hash, matches)?.into_mut())
    }

    /// Returns the minimum occupied entry when a new key exceeds logical capacity.
    pub fn entry_or_min<K: Ord + ?Sized>(
        &mut self,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> Result<
        map::Entry<map::Found<&mut Self>, map::Vacancy<&mut Self, u64>>,
        map::Found<&mut Self>,
    >
    where
        V: Borrow<K>,
    {
        const { assert!(C::MIN != 0) };
        // SAFETY: the nonzero logical capacity retains a spare physical bucket.
        match unsafe { map::raw::spare(self, hash, matches) } {
            Err(occupied) => Ok(map::Entry::Occupied(occupied)),
            Ok(vacant) => match map::Vacancy::new(vacant.with_phase(()), hash) {
                Ok(vacant) => Ok(map::Entry::Vacant(vacant)),
                Err(full) => {
                    let (owner, _, ()) = full.into_parts();
                    // SAFETY: this same exclusive table is full at nonzero capacity.
                    let bucket = unsafe { owner.table.minimum::<K>() };
                    Err(map::Found { owner, bucket })
                }
            },
        }
    }

    pub fn try_entry(
        &mut self,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> Option<map::Entry<map::Found<&mut Self>, map::Vacancy<&mut Self, u64>>> {
        match map::raw::Insertion::entry(self, hash, matches) {
            map::Entry::Occupied(occupied) => Some(map::Entry::Occupied(occupied)),
            map::Entry::Vacant(vacant) => vacant.map(map::Entry::Vacant),
        }
    }

    pub fn occupied(
        &mut self,
        hash: u64,
        matches: impl Fn(&V) -> bool,
    ) -> Option<map::Found<&mut Table<V, C>>> {
        map::raw::Query::find(self, hash, matches)
    }

    pub fn try_insert(
        &mut self,
        hash: u64,
        value: V,
        matches: impl Fn(&V) -> bool,
    ) -> Result<(), errors::Insert<V>> {
        match map::raw::Insertion::reserve(self, hash, matches) {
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

    pub fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.table.values()
    }

    fn remove_at(&mut self, bucket: map::raw::Occupied) -> V {
        self.len -= 1;
        // SAFETY: removal consumes this exact occupied bucket and exclusive owner.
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
unsafe impl<'a, V, C: depot::raw::Count> map::raw::Query for &'a Table<V, C> {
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
unsafe impl<'a, V, C: depot::raw::Count> map::raw::Query for &'a mut Table<V, C> {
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

unsafe impl<'a, V, C: depot::raw::Count> map::raw::Insertion for &'a mut Table<V, C> {
    type Vacant = map::Vacancy<&'a mut Table<V, C>, u64>;

    fn vacant(entry: map::Vacancy<Self>, hash: u64) -> Option<Self::Vacant> {
        Self::Vacant::new(entry, hash).ok()
    }
}

impl<V, C: depot::raw::Count> Drop for Table<V, C> {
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

impl<'a, V, C: depot::raw::Count> map::Found<&'a mut Table<V, C>> {
    pub fn replace(self, hash: u64, value: V) -> &'a mut V {
        let (map, bucket) = self.into_parts();
        drop(map.remove_at(bucket));
        // SAFETY: removal retained one logical and physical vacancy in this owner.
        let bucket = unsafe { map.table.directory.vacant(hash) };
        map::Vacancy {
            owner: map,
            bucket,
            phase: hash,
        }
        .insert(value)
    }

    pub fn into_mut(self) -> &'a mut V {
        let (map, bucket) = self.into_parts();
        // SAFETY: the consumed capability retains this initialized payload's original exclusive loan.
        unsafe { map.table.payload_mut(&bucket) }
    }
}

impl<V, C: depot::raw::Count> map::Found<&mut Table<V, C>> {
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

impl<'a, V, C: depot::raw::Count> map::Vacancy<&'a mut Table<V, C>, u64> {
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

/// The retained table and admission context own one unused logical entry.
/// Its nonempty directory has spare capacity through the consuming query.
pub struct Available;

impl depot::raw::Sealed for Available {}

/// This exact table retains an initialized entry with the retained hash, satisfying
/// every invocation of the retained matcher throughout the query. Its context
/// preserves membership until the occupied entry and original context are returned.
pub struct Member;

impl depot::raw::Sealed for Member {}

unsafe impl<V, C: depot::raw::Count> map::raw::Mutation for &mut Table<V, C> {
    unsafe fn table_mut(&mut self) -> &mut map::raw::Table<V> {
        &mut self.table
    }

    unsafe fn shift(&mut self, hole: &map::raw::Vacant, next: &map::raw::Occupied, hash: u64) {
        unsafe { self.table.shift(hole, next, hash) };
    }
}
