use o3::{
    base::num::bounded,
    depot::map::{
        Entry,
        keyed::{
            self, Hashed,
            pool::{Allot, Gone, Live, Lodging, Park, Pool, Room, Steady},
            ring,
            spool::{Spool, Tie, sparse},
        },
        ledger,
    },
};
use std::{cell::Cell, marker::PhantomData, num::NonZero};

#[derive(Clone, Copy)]
pub struct Id(pub u64);

#[derive(Debug, PartialEq, Eq)]
pub struct Record<T, const HOMES: u64> {
    pub id: u64,
    pub body: T,
}

impl<T, const H: u64> keyed::Cell for Record<T, H> {
    fn home(&self) -> u64 {
        self.id % H
    }
}

impl<T, const H: u64> keyed::Probe<Record<T, H>> for Id {
    fn hash(self) -> u64 {
        self.0 % H
    }

    fn same(self, item: &Record<T, H>) -> Option<&Record<T, H>> {
        (item.id == self.0).then_some(item)
    }
}

impl<T, const H: u64> keyed::Key<Record<T, H>> for Id {
    type Rest = T;

    fn make(self, body: T) -> Record<T, H> {
        Record { id: self.0, body }
    }
}

impl ring::Serial for Id {
    fn ordinal(self) -> u64 {
        self.0
    }
}

pub struct Slots<T, M = u8> {
    rows: Vec<Option<(Option<M>, T)>>,
    free: Vec<u32>,
}

impl<T, M> Slots<T, M> {
    pub fn new(limit: u32) -> Self {
        Self {
            rows: (0..limit).map(|_| None).collect(),
            free: (0..limit).rev().collect(),
        }
    }

    pub fn held(&self) -> usize {
        self.rows.iter().flatten().count()
    }

    fn row(&self, slot: NonZero<u32>) -> Option<&(Option<M>, T)> {
        self.rows.get(slot.get() as usize - 1)?.as_ref()
    }

    fn row_mut(&mut self, slot: NonZero<u32>) -> &mut (Option<M>, T) {
        let Some(row) = self.rows[slot.get() as usize - 1].as_mut() else {
            unreachable!("live")
        };
        row
    }
}

impl<T, M: Copy> Allot for Slots<T, M> {
    fn room(&self) -> Option<NonZero<u32>> {
        NonZero::new(self.free.last()? + 1)
    }
}

impl<T, M: Copy> Pool for Slots<T, M> {
    type Record = T;
    type Mark = M;

    fn limit(&self) -> usize {
        self.rows.len()
    }

    fn fill(room: Room<'_, Self>, record: T) {
        let (owner, slot) = room.into_parts();
        assert_eq!(owner.free.pop().map(|at| at + 1), Some(slot.get()));
        let row = &mut owner.rows[slot.get() as usize - 1];
        assert!(row.replace((None, record)).is_none());
    }

    fn live(&self, slot: Live<Self>) -> &T {
        let Some((_, record)) = self.row(slot.slot()) else {
            unreachable!("live")
        };
        record
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut T {
        &mut self.row_mut(slot.slot()).1
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let at = slot.slot().get() - 1;
        self.free.push(at);
        let Some((_, record)) = self.rows[at as usize].take() else {
            unreachable!("live")
        };
        Gone {
            record,
            moved: None,
        }
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging<M> {
        match self.row(slot) {
            Some((Some(mark), _)) => Lodging::Parked(*mark),
            Some((None, _)) => Lodging::Listed,
            None => Lodging::Absent,
        }
    }
}

impl<T> Park for Slots<T> {
    fn mark(&self, slot: Live<Self>) -> Option<u8> {
        let Some((mark, _)) = self.row(slot.slot()) else {
            unreachable!("live")
        };
        *mark
    }

    fn park(&mut self, slot: Live<Self>, mark: u8) {
        self.row_mut(slot.slot()).0 = Some(mark);
    }

    fn list(&mut self, slot: Live<Self>) {
        self.row_mut(slot.slot()).0 = None;
    }

    fn set(&mut self, slot: Live<Self>, mark: u8) {
        self.row_mut(slot.slot()).0 = Some(mark);
    }
}

impl<T, M: Copy> Steady for Slots<T, M> {}

#[derive(Clone, Copy)]
pub struct Map<M>(PhantomData<M>);

impl<M: ledger::Mode> ledger::Format for Map<M> {
    type Header = ();
    type Mode = M;
    const CHARGE: u32 = 32;
    const BITS: u32 = 27;
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Odd(pub NonZero<u32>);

type Ties<const N: usize> = [Option<Tie<Odd>>; N];

impl Odd {
    pub fn listed<P: Steady, const F: usize, const S: usize>(
        table: &Spool<P, Self, Ties<F>, Ties<S>>,
        span: u32,
    ) -> usize {
        (0..span)
            .filter(|ordinal| table.slot(Self::nth(*ordinal)).is_some())
            .count()
    }

    pub fn nth(ordinal: u32) -> Self {
        Self(NonZero::<u32>::MIN | (2 * ordinal))
    }
}

impl ring::Serial for Odd {
    fn ordinal(self) -> u64 {
        u64::from(self.0.get() >> 1)
    }
}

impl keyed::Cell for Odd {
    fn home(&self) -> u64 {
        u64::from(self.0.get()).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32
    }
}

pub trait Select<O, V> {
    fn occupied(self) -> Option<O>;
    fn vacant(self) -> Option<V>;
}

impl<O, V> Select<O, V> for Entry<O, V> {
    fn occupied(self) -> Option<O> {
        match self {
            Entry::Vacant(_) => None,
            Entry::Occupied(found) => Some(found),
        }
    }

    fn vacant(self) -> Option<V> {
        match self {
            Entry::Occupied(_) => None,
            Entry::Vacant(free) => Some(free),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Query(pub u64, pub u64);

impl Query {
    pub fn new(hash: u64, payload: usize) -> Self {
        Self(hash, payload as u64)
    }

    pub fn collision<K>(key: K) -> Hashed<K> {
        Hashed { key, hash: 0 }
    }
}

#[derive(Clone, Copy)]
pub struct Row<V> {
    pub key: Query,
    pub value: V,
}

impl<V> keyed::Cell for Row<V> {
    fn home(&self) -> u64 {
        self.key.0
    }
}

impl<V> keyed::Probe<Row<V>> for Query {
    fn hash(self) -> u64 {
        self.0
    }
    fn same(self, item: &Row<V>) -> Option<&Row<V>> {
        (self == item.key).then_some(item)
    }
}

impl<V> keyed::Key<Row<V>> for Query {
    type Rest = V;
    fn make(self, value: V) -> Row<V> {
        Row { key: self, value }
    }
}

#[derive(Clone, Copy)]
pub struct Visits<'a>(pub &'a Cell<u64>);

impl<V> keyed::Probe<Row<V>> for Visits<'_> {
    fn hash(self) -> u64 {
        1
    }
    fn same(self, item: &Row<V>) -> Option<&Row<V>> {
        assert_eq!(self.0.get(), item.key.1);
        self.0.set(self.0.get() + 1);
        None
    }
}

#[derive(Debug, Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
#[repr(align(64))]
pub struct Aligned(pub u64);

impl keyed::Cell for Aligned {
    fn home(&self) -> u64 {
        7
    }
}

impl From<Aligned> for u64 {
    fn from(value: Aligned) -> Self {
        value.0
    }
}

pub struct Model {
    pub key: u64,
    pub value: u64,
    pub priority: (u64, u64),
}

pub struct ResidentHash<'a>(pub &'a Cell<u64>);

impl sparse::Hash for ResidentHash<'_> {
    fn hash(&self, _: &bounded::U64<0, { u64::MAX >> 2 }>) -> u64 {
        self.0.get()
    }
}

#[derive(Clone, Copy)]
pub struct Collision<'a, K>(pub &'a Cell<usize>, pub K);

impl<K: Copy + Eq> keyed::Probe<K> for Collision<'_, K> {
    fn hash(self) -> u64 {
        self.0.set(self.0.get() + 1);
        u64::MAX
    }

    fn same(self, item: &K) -> Option<&K> {
        (self.1 == *item).then_some(item)
    }
}

impl<K: Copy + Eq> keyed::Key<K> for Collision<'_, K> {
    type Rest = ();

    fn make(self, (): ()) -> K {
        self.1
    }
}
