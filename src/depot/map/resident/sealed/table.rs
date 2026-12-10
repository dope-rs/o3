use std::{convert::Infallible, marker::PhantomData, mem};

use crate::{
    alloc::{self, BoxSliceExt as _, VecExt as _},
    base::marker::ThreadBound,
    depot::{
        map,
        map::resident::{self, Key, Occupied, Plan, Vacant, scoped},
        queue::links,
    },
};

/// Owns the directory, initialized record prefix, free chain and finite generations.
pub struct Table<T, H, const MAX: u32> {
    pub(in crate::depot::map::resident) records:
        Vec<resident::raw::Record<mem::MaybeUninit<T>, MAX>>,
    pub(in crate::depot::map::resident) buckets: Box<[Option<links::Index>]>,
    pub(super) free: Option<links::Index>,
    pub(super) available: u32,
    pub(in crate::depot::map::resident) hash: H,
    bound: PhantomData<ThreadBound>,
}

type Entry<'a, T, H, const MAX: u32, O> =
    map::Entry<(Occupied<'a, T, H, MAX>, O), Option<Vacant<'a, T, H, MAX>>>;

type Scan<O> = map::Entry<(map::raw::Occupied, links::Index, O), map::raw::Vacant>;

impl<T, H: map::Hasher<resident::Id>, const MAX: u32> Table<T, H, MAX> {
    pub fn try_new(plan: Plan, hash: H) -> Result<Self, alloc::Error> {
        let records = Vec::try_new(plan.records as usize)?;
        let buckets = if plan.records == 0 {
            0
        } else {
            plan.buckets.get() as usize
        };
        Ok(Self {
            records,
            buckets: Box::try_repeat(buckets, None)?,
            free: None,
            available: plan.records,
            hash,
            bound: PhantomData,
        })
    }

    pub const fn available(&self) -> usize {
        self.available as usize
    }

    pub fn get(&self, key: Key<MAX>) -> Option<&T> {
        Some(&self.record(key, None)?.value)
    }

    pub fn lookup(&self, key: Key<MAX>, id: resident::Id) -> Option<&T> {
        Some(&self.record(key, Some(id))?.value)
    }

    pub fn id(&self, key: Key<MAX>) -> Option<resident::Id> {
        Some(self.record(key, None)?.id())
    }

    pub fn find(&self, id: resident::Id) -> Option<(Key<MAX>, &T)> {
        let map::Entry::Occupied((_, index, row)) = self.seek(id, |row| row)? else {
            return None;
        };
        Some((Key::new(index, row.generation), &row.value))
    }

    pub fn key(&self, id: resident::Id) -> Option<Key<MAX>> {
        Some(self.find(id)?.0)
    }

    pub fn entry(
        &mut self,
        id: resident::Id,
    ) -> map::Entry<Occupied<'_, T, H, MAX>, Option<Vacant<'_, T, H, MAX>>> {
        match self.entry_map(id, |_value| ()) {
            map::Entry::Occupied((entry, ())) => map::Entry::Occupied(entry),
            map::Entry::Vacant(entry) => map::Entry::Vacant(entry),
        }
    }

    /// Reads one value from the matched record and retains its exclusive entry.
    pub fn entry_with<O: Copy + for<'a> From<&'a T>>(
        &mut self,
        id: resident::Id,
    ) -> Entry<'_, T, H, MAX, O> {
        self.entry_map(id, |value| O::from(value))
    }

    fn entry_map<O: Copy>(
        &mut self,
        id: resident::Id,
        read: impl Fn(&T) -> O,
    ) -> Entry<'_, T, H, MAX, O> {
        match self.seek(id, |row| read(&row.value)) {
            Some(map::Entry::Occupied((bucket, index, value))) => map::Entry::Occupied((
                Occupied {
                    table: self,
                    bucket: Some(bucket),
                    index,
                },
                value,
            )),
            Some(map::Entry::Vacant(bucket)) if self.available != 0 => {
                map::Entry::Vacant(Some(Vacant {
                    table: self,
                    bucket,
                    id,
                }))
            }
            Some(map::Entry::Vacant(_)) | None => map::Entry::Vacant(None),
        }
    }

    fn seek<'a, O: Copy>(
        &'a self,
        id: resident::Id,
        read: impl Fn(&'a resident::raw::Record<T, MAX>) -> O,
    ) -> Option<Scan<O>> {
        let Ok(found) = map::raw::scan::<_, Infallible, _, true>(
            self,
            self.hash.hash(&id),
            |(bucket, index)| {
                // SAFETY: the directory supplies a live index from this table.
                let row = unsafe { resident::raw::published(self, index) };
                Ok(row.has_id(id).then(|| (bucket, index, read(row))))
            },
        );
        found
    }

    pub fn exact(
        &mut self,
        key: Key<MAX>,
        id: resident::Id,
    ) -> Result<Occupied<'_, T, H, MAX>, &mut Self> {
        if self.record(key, Some(id)).is_none() {
            return Err(self);
        }
        Ok(Occupied {
            table: self,
            bucket: None,
            index: resident::raw::slot(key),
        })
    }

    pub fn scope<R>(
        &mut self,
        run: impl for<'id> FnOnce(scoped::Scope<'_, 'id, T, H, MAX>) -> R,
    ) -> R {
        run(scoped::Scope::new(self))
    }

    fn record(
        &self,
        key: Key<MAX>,
        id: Option<resident::Id>,
    ) -> Option<&resident::raw::Record<T, MAX>> {
        let record = self.records.get(key.index() as usize)?;
        let live = match id {
            Some(id) => record.has_id(id),
            None => record.is_live(),
        };
        if live && record.generation.get() == key.generation() {
            // SAFETY: both successful predicates exclude the free tag.
            Some(unsafe { record.live() })
        } else {
            None
        }
    }
}

impl<T, H, const MAX: u32> Drop for Table<T, H, MAX> {
    fn drop(&mut self) {
        if mem::needs_drop::<T>() {
            for record in &mut self.records {
                if record.is_live() {
                    // SAFETY: each live record owns one initialized value.
                    unsafe { record.value.assume_init_drop() };
                }
            }
        }
    }
}
