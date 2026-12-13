use std::marker::PhantomData;

use crate::{
    alloc,
    base::{cell::region, marker::ThreadBound, num::Generation},
    depot::{
        capacity::Full,
        map::{
            self, Entry,
            keyed::{
                Cells, Grip, Selected,
                sealed::{
                    cells::{self, At, Met, Origin, Test},
                    rows::{Rows, Vacancy},
                },
                spool::{
                    self,
                    scope::{Fresh, Lease, Retire, Scope},
                    sparse::{Hash, Id},
                },
            },
        },
        queue::links::Index,
    },
};

type Scan<'a, T, const MAX: u32> = Entry<(At, Index, Generation<MAX>, &'a T), At>;
type Found<'a, T, H, const MAX: u32> = Entry<Occupied<'a, T, H, MAX>, Vacant<'a, T, H, MAX>>;
type Ticket<'s, 'id, T, H, const MAX: u32> =
    Entry<Lease<'id, Table<T, H, MAX>>, Vacant<'s, T, H, MAX, region::Seed<'id>>>;

pub struct Table<T, H, const MAX: u32> {
    rows: Rows<T, Generation<MAX>, u64>,
    buckets: Cells<Box<[Option<Index>]>>,
    hash: H,
    bound: PhantomData<ThreadBound>,
}

pub struct Occupied<'a, T, H, const MAX: u32, B = ()> {
    table: &'a mut Table<T, H, MAX>,
    bucket: Option<u32>,
    index: Index,
    brand: PhantomData<fn(B) -> B>,
}

pub struct Vacant<'a, T, H, const MAX: u32, B = ()> {
    table: &'a mut Table<T, H, MAX>,
    bucket: u32,
    next: Vacancy,
    id: Id,
    brand: PhantomData<fn(B) -> B>,
}

struct Source<'a, T, H, const MAX: u32> {
    rows: &'a Rows<T, Generation<MAX>, u64>,
    hash: &'a H,
}

struct Find<'a, T, H, const MAX: u32> {
    table: &'a Table<T, H, MAX>,
    id: Id,
}

struct Member(u64, Index);

impl Test<Index> for Member {
    type Hit = Met;

    fn home(&self) -> u64 {
        self.0
    }

    fn test(&self, cell: &Index) -> Option<Met> {
        (*cell == self.1).then_some(Met)
    }
}

impl<T, H: Hash, const MAX: u32> Origin<Index> for Source<'_, T, H, MAX> {
    fn home(&self, index: &Index) -> u64 {
        let live = Selected(self.rows, *index);
        self.hash.hash(&Id::mask(Rows::stamped(live).2))
    }
}

impl<'a, T, H: Hash, const MAX: u32> Test<Index> for Find<'a, T, H, MAX> {
    type Hit = (Generation<MAX>, &'a T);

    fn home(&self) -> u64 {
        self.table.hash.hash(&self.id)
    }

    fn test(&self, index: &Index) -> Option<Self::Hit> {
        let live = Selected(&self.table.rows, *index);
        let (epoch, value, tag) = Rows::stamped(live);
        (tag == self.id.get()).then_some((epoch, value))
    }
}

impl<T, H: Hash, const MAX: u32> Table<T, H, MAX> {
    pub fn try_new(plan: map::Plan, hash: H) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Rows::try_new(plan.capacity())?,
            buckets: Cells {
                rows: alloc::Global.try_repeat(plan.buckets(), None)?,
            },
            hash,
            bound: PhantomData,
        })
    }

    pub const fn available(&self) -> usize {
        self.rows.available().get()
    }

    fn seek(&self, id: Id) -> Option<Scan<'_, T, MAX>> {
        if self.buckets.count() == 0 {
            return None;
        }
        Some(
            match cells::walk(self.buckets.thin(), &Find { table: self, id }) {
                Entry::Occupied((seen, (epoch, value))) => {
                    Entry::Occupied((seen.at, *seen.cell, epoch, value))
                }
                Entry::Vacant(at) => Entry::Vacant(at),
            },
        )
    }

    fn grip(&self, index: Index) -> Grip<MAX> {
        let epoch = Rows::project(Selected(&self.rows, index)).0;
        Grip::new(index.position(), epoch)
    }

    fn update(&mut self, index: Index) -> &mut T {
        Rows::update(Selected(&mut self.rows, index))
    }

    fn record(&self, key: Grip<MAX>, id: Option<Id>) -> Option<(Index, &T, u64)> {
        let index = key.slot().into();
        let (epoch, value, tag) = self.rows.at(index, id)?;
        (epoch.get() == (key.raw().get() >> 32) as u32).then_some((index, value, tag))
    }

    pub fn get(&self, key: Grip<MAX>) -> Option<&T> {
        Some(self.record(key, None)?.1)
    }

    pub fn lookup(&self, key: Grip<MAX>, id: Id) -> Option<&T> {
        Some(self.record(key, Some(id))?.1)
    }

    pub fn id(&self, key: Grip<MAX>) -> Option<Id> {
        Some(Id::mask(self.record(key, None)?.2))
    }

    pub fn found(&self, id: Id) -> Option<(Grip<MAX>, &T)> {
        let Entry::Occupied((_, index, epoch, value)) = self.seek(id)? else {
            return None;
        };
        Some((Grip::new(index.position(), epoch), value))
    }

    pub fn exact(&mut self, key: Grip<MAX>, id: Id) -> Result<Occupied<'_, T, H, MAX>, &mut Self> {
        match self.record(key, Some(id)) {
            Some((index, _, _)) => Ok(self.held(index, None)),
            None => Err(self),
        }
    }

    fn held(&mut self, index: Index, bucket: Option<u32>) -> Occupied<'_, T, H, MAX> {
        Occupied {
            table: self,
            bucket,
            index,
            brand: PhantomData,
        }
    }

    pub fn entry(&mut self, id: Id) -> Result<Found<'_, T, H, MAX>, Full> {
        match self.seek(id) {
            Some(Entry::Occupied((bucket, index, _, _))) => {
                Ok(Entry::Occupied(self.held(index, Some(bucket.0 as u32))))
            }
            Some(Entry::Vacant(bucket)) => Ok(Entry::Vacant(Vacant {
                next: self.rows.probe().ok_or(Full)?,
                table: self,
                bucket: bucket.0 as u32,
                id,
                brand: PhantomData,
            })),
            None => Err(Full),
        }
    }
}

impl<'a, T, H, const MAX: u32, B> Vacant<'a, T, H, MAX, B> {
    pub fn insert(self, value: T) -> Occupied<'a, T, H, MAX, B> {
        let index = self.next.store(&mut self.table.rows, self.id, value);
        *self.table.buckets.wide().cell(At(self.bucket as usize)) = Some(index);
        Occupied {
            table: self.table,
            bucket: Some(self.bucket),
            index,
            brand: PhantomData,
        }
    }
}

impl<T, H: Hash, const MAX: u32, B> Occupied<'_, T, H, MAX, B> {
    pub fn get(&self) -> &T {
        Rows::project(Selected(&self.table.rows, self.index)).1
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.table.update(self.index)
    }

    pub fn key(&self) -> Grip<MAX> {
        self.table.grip(self.index)
    }

    pub fn remove(self) -> T {
        let table = self.table;
        let index = self.index;
        let source = Source {
            rows: &table.rows,
            hash: &table.hash,
        };
        let mut lane = table.buckets.wide();
        let bucket = match self.bucket {
            Some(bucket) => At(bucket as usize),
            None => lane.lend().locate(&Member(source.home(&index), index)).at(),
        };
        *lane.lend().cell(bucket) = None;
        lane.mend_by(bucket, &source);
        Rows::take(Selected(&mut table.rows, index))
    }
}

impl<'id, T, H: Hash, const MAX: u32> Scope<'_, 'id, Table<T, H, MAX>> {
    pub fn find(&self, id: Id) -> Option<Grip<MAX>> {
        Some(self.spool.found(id)?.0)
    }

    pub fn exact(&self, key: Grip<MAX>, id: Id) -> Option<Lease<'id, Table<T, H, MAX>>> {
        Some(Lease::new(self.spool.record(key, Some(id))?.0.position()))
    }

    pub fn entry(&mut self, id: Id) -> Result<Ticket<'_, 'id, T, H, MAX>, Full> {
        match self.spool.entry(id)? {
            Entry::Occupied(row) => Ok(Entry::Occupied(Lease::new(row.index.position()))),
            Entry::Vacant(free) => Ok(Entry::Vacant(Vacant {
                table: free.table,
                bucket: free.bucket,
                next: free.next,
                id: free.id,
                brand: PhantomData,
            })),
        }
    }

    pub fn key(&self, lease: &Lease<'id, Table<T, H, MAX>>) -> Grip<MAX> {
        self.spool.grip(lease.slot().into())
    }

    pub fn get_mut(&mut self, lease: &Lease<'id, Table<T, H, MAX>>) -> &mut T {
        self.spool.update(lease.slot().into())
    }
}

impl<'id, T, H, const MAX: u32> Occupied<'_, T, H, MAX, region::Seed<'id>> {
    pub fn publish(self) -> spool::Issued<'id, Table<T, H, MAX>> {
        Lease::publish(self.index.position())
    }
}

impl<'id, T, H: Hash, const MAX: u32> Retire<'_, 'id, Table<T, H, MAX>> {
    pub fn occupied(
        &mut self,
        fresh: Fresh<'id, Table<T, H, MAX>, Table<T, H, MAX>>,
    ) -> Occupied<'_, T, H, MAX> {
        self.spool.held(fresh.slot.into(), None)
    }
}

const _: () = {
    assert!(Rows::<[u32; 3], Generation, u64>::SLOT_SIZE == 24);
    assert!(size_of::<Option<Index>>() == 4);
    assert!(size_of::<Vacant<'_, [u32; 3], (), 1>>() == 3 * size_of::<usize>());
    assert!(size_of::<Table<[u32; 3], (), 1>>() == 5 * size_of::<usize>());
};
