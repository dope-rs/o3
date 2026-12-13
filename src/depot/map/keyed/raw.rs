use std::{
    marker::PhantomData,
    mem::{self, MaybeUninit},
    num::NonZero,
    ptr::NonNull,
};

use crate::{alloc, base::marker::ThreadBound};

use crate::depot::{
    capacity,
    map::{
        Entry, Plan,
        keyed::{
            Cell, Cells, Key, Probe, Sealed,
            pool::{Cut, Held, Park, Pool},
        },
    },
};

unsafe impl crate::depot::raw::Count for Plan {
    const MAX: u32 = Plan::MAX.get() as u32;

    fn count(self) -> capacity::Count {
        self.capacity
    }
}

pub trait Adopt: Sealed + Sized {
    /// # Safety
    /// The cell count is a non-zero power of two.
    unsafe fn adopt(self) -> Cells<Self> {
        Cells { rows: self }
    }
}

impl<C> Adopt for &[Option<C>] {}

impl<C> Adopt for &mut [Option<C>] {}

pub struct Parked<'a, O>(&'a mut O);

impl<'a, O> From<Held<'a, O, false>> for Parked<'a, O> {
    fn from(row: Held<'a, O, false>) -> Self {
        Self(row.owner)
    }
}

impl<'a, O> From<&'a mut O> for Parked<'a, O> {
    fn from(owner: &'a mut O) -> Self {
        Self(owner)
    }
}

impl<O: Cut> Parked<'_, O>
where
    O::Pool: Park,
{
    pub fn get_mut(
        &mut self,
        slot: NonZero<u32>,
    ) -> Option<(Held<'_, O, false>, <O::Pool as Pool>::Mark)> {
        let mark = self.0.pool().parked(slot)?;
        Some((Held::of(self.0, slot), mark))
    }
}

#[derive(Clone, Copy)]
struct Link {
    hash: u32,
    slot: NonZero<u32>,
}

impl Link {
    fn index(self) -> usize {
        (self.slot.get() - 1) as usize
    }
}

impl Cell for Link {
    fn home(&self) -> u64 {
        u64::from(self.hash)
    }
}

struct Layout<K, V> {
    count: u32,
    buckets: u32,
    owner: PhantomData<(K, V, ThreadBound)>,
}

unsafe impl<K, V> alloc::raw::Shape for Layout<K, V> {
    type Root = MaybeUninit<(K, V)>;
    type Tail = Option<Link>;
    type Extra = MaybeUninit<NonZero<u32>>;
    type Last = ();

    fn len(&self) -> usize {
        self.count as usize
    }

    fn tail_len(&self) -> usize {
        self.buckets as usize
    }
}

pub struct Sparse<K, V> {
    layout: Layout<K, V>,
    links: NonNull<Option<Link>>,
    pairs: NonNull<(K, V)>,
    free: NonNull<NonZero<u32>>,
    len: u32,
    built: u32,
}

#[derive(Debug)]
pub enum Conflict<V> {
    Full(V),
    Occupied(V),
}

struct Search<K, V, Q> {
    key: Q,
    hash: u32,
    pairs: NonNull<(K, V)>,
}

impl<K, V, Q: Probe<K>> Probe<Link> for &Search<K, V, Q> {
    fn hash(self) -> u64 {
        u64::from(self.hash)
    }

    fn same(self, link: &Link) -> Option<&Link> {
        if self.hash != link.hash {
            return None;
        }
        let pair = unsafe { self.pairs.add(link.index()).as_ref() };
        self.key.same(&pair.0)?;
        Some(link)
    }
}

impl<K, V, Q: Probe<K>> Key<Link> for &Search<K, V, Q> {
    type Rest = NonZero<u32>;

    fn make(self, slot: Self::Rest) -> Link {
        Link {
            hash: self.hash,
            slot,
        }
    }
}

impl<K, V> Sparse<K, V> {
    pub fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        use crate::alloc::raw::Shape;

        let count = plan.capacity();
        let buckets = plan.buckets();
        let size = alloc::raw::Bundle::try_layout::<Layout<K, V>>(count.get(), buckets)?;
        let layout = Layout {
            count: count.raw(),
            buckets: buckets as u32,
            owner: PhantomData,
        };
        let root = alloc::raw::Layout::<u8>::try_allocate(size)?;
        let links = unsafe { root.add(layout.offset()).cast::<Option<Link>>() };
        for index in 0..buckets {
            unsafe { links.add(index).write(None) };
        }
        Ok(Self {
            links,
            pairs: root.cast(),
            free: unsafe { root.add(layout.extra()).cast() },
            layout,
            len: 0,
            built: 0,
        })
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn directory(&self) -> NonNull<[Option<Link>]> {
        NonNull::slice_from_raw_parts(self.links, self.layout.buckets as usize)
    }

    fn search<Q: Probe<K>>(&self, key: Q) -> Search<K, V, Q> {
        Search {
            key,
            hash: key.hash() as u32,
            pairs: self.pairs,
        }
    }

    pub fn try_insert<Q: Key<K, Rest = ()>>(
        &mut self,
        key: Q,
        value: V,
    ) -> Result<(), Conflict<V>> {
        if self.layout.count == 0 {
            return Err(Conflict::Full(value));
        }
        let query = self.search(key);
        let mut cells = unsafe { self.directory().as_mut().adopt() };
        let vacant = match cells.entry(&query) {
            Entry::Occupied(_) => return Err(Conflict::Occupied(value)),
            Entry::Vacant(vacant) => vacant,
        };
        let (slot, key) = if self.built != self.len {
            let slot = unsafe { self.free.add((self.built - self.len - 1) as usize).read() };
            (slot, key.make(()))
        } else if self.built < self.layout.count {
            let key = key.make(());
            let slot = NonZero::<u32>::MIN.saturating_add(self.built);
            self.built = slot.get();
            (slot, key)
        } else {
            return Err(Conflict::Full(value));
        };
        unsafe {
            self.pairs
                .add((slot.get() - 1) as usize)
                .write((key, value))
        };
        vacant.insert(slot);
        self.len += 1;
        Ok(())
    }

    fn find(&self, key: impl Probe<K>) -> Option<NonNull<(K, V)>> {
        if self.is_empty() {
            return None;
        }
        let cells = unsafe { self.directory().as_ref().adopt() };
        let link = cells.get(&self.search(key))?;
        Some(unsafe { self.pairs.add(link.index()) })
    }

    pub fn get(&self, key: impl Probe<K>) -> Option<&V> {
        Some(&unsafe { self.find(key)?.as_ref() }.1)
    }

    pub fn get_mut(&mut self, key: impl Probe<K>) -> Option<&mut V> {
        Some(&mut unsafe { self.find(key)?.as_mut() }.1)
    }

    pub fn remove(&mut self, key: impl Probe<K>) -> Option<V> {
        if self.is_empty() {
            return None;
        }
        let mut cells = unsafe { self.directory().as_mut().adopt() };
        let link = cells.remove(&self.search(key))?;
        unsafe {
            self.free
                .add((self.built - self.len) as usize)
                .write(link.slot)
        };
        self.len -= 1;
        Some(unsafe { self.pairs.add(link.index()).read() }.1)
    }
}

impl<K, V> Drop for Sparse<K, V> {
    fn drop(&mut self) {
        if mem::needs_drop::<(K, V)>() && !self.is_empty() {
            for link in unsafe { self.directory().as_ref() }.iter().flatten() {
                unsafe { self.pairs.add(link.index()).drop_in_place() };
            }
        }
        unsafe {
            alloc::raw::Layout::deallocate(alloc::raw::Shape::layout(&self.layout), self.pairs)
        };
    }
}

const _: () = {
    assert!(size_of::<Sparse<(), ()>>() == 5 * size_of::<usize>());
    assert!(size_of::<Sparse<(), ()>>() == size_of::<Option<Sparse<(), ()>>>());
};
