use std::{
    cell::{Cell, UnsafeCell},
    marker::PhantomData,
    mem::MaybeUninit,
    num::NonZero,
};

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    depot::{
        self, capacity, index,
        map::{
            Entry, Plan,
            keyed::exact::{Index, Refusal, phase},
        },
        queue::links,
    },
};

#[derive(Clone, Copy)]
pub struct Stored<K> {
    word: NonZero<u64>,
    index: usize,
    key: PhantomData<fn(K) -> K>,
}

#[repr(C)]
pub struct Row<K, V> {
    word: Cell<u64>,
    value: UnsafeCell<MaybeUninit<V>>,
    key: PhantomData<fn(K) -> K>,
}

pub struct Table<K, V, H = ()> {
    rows: array::raw::Block<Row<K, V>, capacity::Count, Cell<u32>>,
    head: H,
    pair: PhantomData<(K, V, ThreadBound)>,
}

pub struct Slot<'a, K, V, H, P> {
    root: &'a Table<K, V, H>,
    index: usize,
    key: K,
    phase: PhantomData<P>,
}

impl<'a, K, V, H, P> Slot<'a, K, V, H, P> {
    fn new(root: &'a Table<K, V, H>, index: usize, key: K) -> Self {
        Self {
            root,
            index,
            key,
            phase: PhantomData,
        }
    }
}

type Occupied<'a, K, V, H> = Slot<'a, K, V, H, phase::Occupied>;

type Vacant<'a, K, V, H> = Slot<'a, K, V, H, phase::Vacant>;

struct Written<S>(S);

pub struct Peer<'a, K, V> {
    row: &'a Row<K, V>,
    index: usize,
}

type Found<'a, K, V, H> = Entry<Occupied<'a, K, V, H>, Vacant<'a, K, V, H>>;

impl<K> Stored<K> {
    pub const fn get(self) -> NonZero<u64> {
        self.word
    }

    pub const fn index(self) -> usize {
        self.index
    }
}

impl<K, V> Drop for Row<K, V> {
    fn drop(&mut self) {
        if self.word.get() != 0 {
            unsafe { self.value.get_mut().assume_init_drop() };
        }
    }
}

impl<K, V> alloc::Blank for Row<K, V> {
    const BLANK: Self = Self {
        word: Cell::new(0),
        value: UnsafeCell::new(MaybeUninit::uninit()),
        key: PhantomData,
    };
}

impl<K: Index, V> Row<K, V> {
    fn stored(&self, index: usize) -> Option<Stored<K>> {
        Some(Stored {
            word: NonZero::new(self.word.get())?,
            index,
            key: PhantomData,
        })
    }

    fn held(&self, key: K) -> Option<&V> {
        if self.word.get() == key.word().get() {
            Some(unsafe { &*self.value.get().cast() })
        } else {
            None
        }
    }

    fn value(&self) -> Option<&V> {
        if self.word.get() != 0 {
            Some(unsafe { &*self.value.get().cast() })
        } else {
            None
        }
    }

    pub fn peer(
        live: depot::raw::Proof<(&[Self], usize), index::Initialized<phase::Occupied>>,
    ) -> Peer<'_, K, V> {
        let (rows, index) = live.into_inner();
        Peer {
            row: unsafe { rows.get_unchecked(index) },
            index,
        }
    }
}

impl<K: Index, V, H: alloc::Blank> Table<K, V, H> {
    pub fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        const {
            assert!(size_of::<Self>() == 2 * size_of::<usize>() + size_of::<H>());
        };
        let rows = array::raw::Block::try_new(plan.capacity(), Cell::new(0))?;
        Ok(Self {
            rows: array::raw::Fill::new(rows).blank(),
            head: H::BLANK,
            pair: PhantomData,
        })
    }
}

impl<K: Index, V, H> Table<K, V, H> {
    pub fn get(&self, key: K) -> Option<&V> {
        self.rows.get(key.index())?.held(key)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.rows.iter().filter_map(Row::value)
    }

    pub fn clear(&mut self) {
        let (len, rows) = self.rows.parts_mut();
        if len.get() != 0 {
            rows.fill_with(|| alloc::Blank::BLANK);
            len.set(0);
        }
    }

    pub const fn len(&self) -> usize {
        self.rows.state().get() as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.rows.state().get() == 0
    }

    pub fn limit(&self) -> usize {
        self.rows.len()
    }

    pub fn rows(&self) -> &[Row<K, V>] {
        &self.rows
    }

    pub const fn head(&self) -> &H {
        &self.head
    }

    pub const fn head_mut(&mut self) -> &mut H {
        &mut self.head
    }

    pub fn scan(&mut self, indices: impl Iterator<Item = usize>) -> Option<Occupied<'_, K, V, H>> {
        let root = &*self;
        for index in indices {
            if let Some(row) = root.rows.get(index)
                && let Some(word) = row.stored(index)
            {
                return Some(Slot::new(root, index, K::key(word)));
            }
        }
        None
    }

    pub fn occupied(&mut self, key: K) -> Option<Occupied<'_, K, V, H>> {
        let root = &*self;
        let index = key.index();
        let row = root.rows.get(index)?;
        if row.word.get() == key.word().get() {
            Some(Slot::new(root, index, key))
        } else {
            None
        }
    }

    pub fn entry(&mut self, key: K) -> Result<Found<'_, K, V, H>, Refusal<K>> {
        const {
            let key = size_of::<K>().next_multiple_of(size_of::<usize>());
            assert!(size_of::<Occupied<'_, K, V, H>>() == 2 * size_of::<usize>() + key);
            assert!(size_of::<Vacant<'_, K, V, H>>() == 2 * size_of::<usize>() + key);
            assert!(size_of::<Peer<'_, K, V>>() == 2 * size_of::<usize>());
            assert!(size_of::<Stored<K>>() == 2 * size_of::<usize>());
        };
        let root = &*self;
        let index = key.index();
        let rows: &[Row<K, V>] = &root.rows;
        let Some(row) = rows.get(index) else {
            let limit = rows.len();
            return Err(Refusal::Outside { key, index, limit });
        };
        let stored = row.stored(index);
        let wanted = key.word();
        match stored {
            Some(word) if word.get() == wanted => Ok(Entry::Occupied(Slot::new(root, index, key))),
            None => Ok(Entry::Vacant(Slot::new(root, index, key))),
            Some(word) => Err(Refusal::Held {
                key,
                stored: K::key(word),
            }),
        }
    }

    pub(in crate::depot) fn resume(
        live: depot::raw::Proof<(&mut Self, usize, K), index::Initialized<phase::Occupied>>,
    ) -> Occupied<'_, K, V, H> {
        let (root, index, key) = live.into_inner();
        Slot::new(root, index, key)
    }

    pub fn adopt(
        live: depot::raw::Proof<(&mut Self, usize), index::Initialized<phase::Occupied>>,
    ) -> Occupied<'_, K, V, H> {
        let (root, index) = live.into_inner();
        let peer = Row::peer(unsafe { depot::raw::Proof::initialized((&root.rows, index)) });
        Slot::new(root, index, peer.key())
    }
}

impl<K: Index, V> Peer<'_, K, V> {
    pub fn key(&self) -> K {
        K::key(Stored {
            word: unsafe { NonZero::new_unchecked(self.row.word.get()) },
            index: self.index,
            key: PhantomData,
        })
    }

    pub const fn as_ptr(&self) -> *mut V {
        self.row.value.get().cast()
    }
}

impl<'a, K: Index, V, H, P> Slot<'a, K, V, H, P> {
    const fn row(&self) -> &Row<K, V> {
        unsafe { &*self.root.rows.as_ptr().add(self.index) }
    }

    pub(in crate::depot) const fn position(&self) -> links::Index {
        unsafe { links::Index::new_usize(self.index) }
    }

    pub const fn key(&self) -> K {
        self.key
    }

    pub const fn root(&self) -> &Table<K, V, H> {
        self.root
    }

    pub const fn as_ptr(&self) -> *mut V {
        self.row().value.get().cast()
    }
}

impl<'a, K: Index, V, H> Slot<'a, K, V, H, phase::Occupied> {
    pub const fn get(&self) -> &V {
        unsafe { &*self.as_ptr() }
    }

    pub const fn get_mut(&mut self) -> &mut V {
        unsafe { &mut *self.as_ptr() }
    }

    pub const fn detach(self) -> &'a mut V {
        unsafe { &mut *self.as_ptr() }
    }

    pub fn into_inner(self) -> V {
        let value = self.as_ptr();
        self.into_uninit();
        unsafe { value.read() }
    }

    pub fn into_uninit(self) -> Vacant<'a, K, V, H> {
        let len = self.root.rows.state();
        self.row().word.set(0);
        len.set(len.get() - 1);
        Slot::new(self.root, self.index, self.key)
    }
}

impl<'a, K: Index, V, H> Slot<'a, K, V, H, phase::Vacant> {
    pub const fn get_mut(&mut self) -> &mut MaybeUninit<V> {
        unsafe { &mut *self.row().value.get() }
    }

    pub fn insert(mut self, value: V) -> Occupied<'a, K, V, H> {
        self.get_mut().write(value);
        Self::publish(Written(self))
    }

    pub fn assume_init(
        slot: depot::raw::Proof<Self, index::Initialized<()>>,
    ) -> Occupied<'a, K, V, H> {
        Self::publish(Written(slot.into_inner()))
    }

    fn publish(Written(slot): Written<Self>) -> Occupied<'a, K, V, H> {
        let len = slot.root.rows.state();
        slot.row().word.set(slot.key.word().get());
        len.set(len.get() + 1);
        Slot::new(slot.root, slot.index, slot.key)
    }
}
