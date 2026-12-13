use std::{
    cell,
    convert::Infallible,
    mem::{self, MaybeUninit},
    num::NonZero,
    ops::ControlFlow,
};

use crate::{
    alloc::{self, array},
    depot::heap::{self, sealed::sink},
    depot::map::{
        Plan,
        keyed::{
            Cell, Key, Probe, Store,
            linked::{Link, Occupied, Table},
            pool::{Allot, Cut, Gone, Held, Listed, Live, Lodging, Planned, Pool, Room, Steady},
        },
    },
};

pub struct Node<K, P, V> {
    home: u32,
    rank: P,
    key: K,
    value: V,
}

#[derive(Clone, Copy, Debug)]
pub struct Hashed<K> {
    pub key: K,
    pub hash: u64,
}

struct Seat<T> {
    spot: cell::Cell<u32>,
    node: MaybeUninit<T>,
}

#[repr(C)]
pub struct Ranked<K, P, V> {
    heap: array::raw::Block<cell::Cell<NonZero<u32>>, usize>,
    seats: Box<[Seat<Node<K, P, V>>]>,
    len: u32,
}

pub struct Minimum<'a, K, P: Ord, V, S> {
    held: Held<'a, Table<Ranked<K, P, V>, S>>,
}

impl<K, P, V> Node<K, P, V> {
    pub const fn key(&self) -> &K {
        &self.key
    }

    pub const fn rank(&self) -> &P {
        &self.rank
    }

    pub const fn value(&self) -> &V {
        &self.value
    }

    pub const fn value_mut(&mut self) -> &mut V {
        &mut self.value
    }

    pub fn into_parts(self) -> (K, P, V) {
        (self.key, self.rank, self.value)
    }
}

impl<K, P, V> Cell for Node<K, P, V> {
    fn home(&self) -> u64 {
        u64::from(self.home)
    }
}

impl<K: Copy + Eq, P, V> Probe<Node<K, P, V>> for Hashed<K> {
    fn hash(self) -> u64 {
        self.hash
    }

    fn same(self, item: &Node<K, P, V>) -> Option<&Node<K, P, V>> {
        if item.key == self.key {
            Some(item)
        } else {
            None
        }
    }
}

impl<K: Copy + Eq, P, V> Key<Node<K, P, V>> for Hashed<K> {
    type Rest = (P, V);

    fn make(self, (rank, value): (P, V)) -> Node<K, P, V> {
        self.node(rank, value)
    }
}

impl<K> Hashed<K> {
    pub fn node<P, V>(self, rank: P, value: V) -> Node<K, P, V> {
        Node {
            home: self.hash as u32,
            rank,
            key: self.key,
            value,
        }
    }
}

impl<T> alloc::Blank for Seat<T> {
    const BLANK: Self = Self {
        spot: cell::Cell::new(u32::MAX),
        node: MaybeUninit::uninit(),
    };
}

impl<T> Seat<T> {
    fn node(&self) -> &T {
        unsafe { self.node.assume_init_ref() }
    }

    fn node_mut(&mut self) -> &mut T {
        unsafe { self.node.assume_init_mut() }
    }
}

impl<K, P, V> Drop for Ranked<K, P, V> {
    fn drop(&mut self) {
        for seat in &mut self.seats {
            if seat.spot.get() < self.len {
                unsafe { seat.node.assume_init_drop() };
            }
        }
    }
}

impl<K, P: Ord, V> Planned for Ranked<K, P, V> {
    fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        let limit = plan.capacity().get();
        let seats = alloc::Global.try_blank(limit + 1)?;
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(limit, ())?);
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let slot = NonZero::<u32>::MIN.saturating_add(vacant.index() as u32);
                    vacant.insert(cell::Cell::new(slot))
                }
                ControlFlow::Break(heap) => {
                    return Ok(Self {
                        heap,
                        seats,
                        len: 0,
                    });
                }
            };
        }
    }
}

impl<K, P, V> Ranked<K, P, V> {
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn seat(&self, slot: NonZero<u32>) -> &Seat<Node<K, P, V>> {
        unsafe { &*self.seats.as_ptr().add(slot.get() as usize) }
    }

    fn seat_mut(&mut self, slot: NonZero<u32>) -> &mut Seat<Node<K, P, V>> {
        unsafe { &mut *self.seats.as_mut_ptr().add(slot.get() as usize) }
    }

    fn rung(&self, spot: u32) -> &cell::Cell<NonZero<u32>> {
        unsafe { &*self.heap.as_ptr().add(spot as usize) }
    }

    fn put(&self, spot: u32, slot: NonZero<u32>) {
        self.rung(spot).set(slot);
        self.seat(slot).spot.set(spot);
    }
}

impl<K, P: Ord, V> Ranked<K, P, V> {
    fn root(&self) -> Option<Listed<Self>> {
        if self.len == 0 {
            None
        } else {
            Some(Listed::new(self.rung(0).get()))
        }
    }

    fn set(&mut self, slot: Live<Self>, rank: P) {
        let slot = slot.slot();
        let seat = self.seat(slot);
        let spot = seat.spot.get();
        let order = rank.cmp(&seat.node().rank);
        let at = unsafe { heap::raw::Source::repair(self, spot, (&rank, slot), order) };
        if at != spot {
            self.put(at, slot);
        }
        self.seat_mut(slot).node_mut().rank = rank;
    }

    fn swap(&mut self, root: NonZero<u32>, record: Node<K, P, V>) -> Node<K, P, V> {
        let at = unsafe { sink::<Self, Plan>(self, 0, (&record.rank, root)) };
        self.put(at, root);
        mem::replace(self.seat_mut(root).node_mut(), record)
    }

    fn pull(&mut self, gone: NonZero<u32>, spot: u32) -> Node<K, P, V> {
        let record = unsafe { self.seat(gone).node.assume_init_read() };
        let end = self.len - 1;
        self.len = end;
        if spot != end {
            let last = self.rung(end).get();
            let at = unsafe { heap::raw::Source::settle(self, spot, self.rank(last)) };
            self.put(at, last);
            self.put(end, gone);
        }
        record
    }

    fn rank(&self, slot: NonZero<u32>) -> (&P, NonZero<u32>) {
        (&self.seat(slot).node().rank, slot)
    }
}

impl<K, P: Ord, V> heap::raw::Source for Ranked<K, P, V> {
    type Rank<'a>
        = (&'a P, NonZero<u32>)
    where
        Self: 'a;

    fn len(&self) -> u32 {
        self.len
    }

    unsafe fn rank(&self, spot: u32) -> Self::Rank<'_> {
        self.rank(self.rung(spot).get())
    }

    unsafe fn shift(&self, from: u32, to: u32) {
        self.put(to, self.rung(from).get());
    }
}

impl<K, P: Ord, V> Allot for Ranked<K, P, V> {
    fn room(&self) -> Option<NonZero<u32>> {
        self.heap.get(self.len as usize).map(cell::Cell::get)
    }
}

impl<K, P: Ord, V> Pool for Ranked<K, P, V> {
    type Record = Node<K, P, V>;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.heap.len()
    }

    fn fill(room: Room<'_, Self>, record: Self::Record) {
        let (owner, slot) = room.into_parts();
        let spot = owner.len;
        owner.len = spot + 1;
        let at = unsafe { heap::raw::Source::rise(owner, spot, (&record.rank, slot)) };
        owner.put(at, slot);
        owner.seat_mut(slot).node.write(record);
    }

    fn live(&self, slot: Live<Self>) -> &Self::Record {
        self.seat(slot.slot()).node()
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut Self::Record {
        self.seat_mut(slot.slot()).node_mut()
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let gone = slot.slot();
        let spot = self.seat(gone).spot.get();
        Gone {
            record: self.pull(gone, spot),
            moved: None,
        }
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        match self.seats.get(slot.get() as usize) {
            Some(seat) if seat.spot.get() < self.len => Lodging::Listed,
            Some(_) | None => Lodging::Absent,
        }
    }
}

impl<K, P: Ord, V> Steady for Ranked<K, P, V> {}

impl<K, P: Ord, V, S: Store<Option<Link>>> Table<Ranked<K, P, V>, S> {
    pub fn peek(&self) -> Option<&Node<K, P, V>> {
        let root = self.pool.root()?;
        Some(self.pool.live(root.live()))
    }

    pub fn peek_mut(&mut self) -> Option<Minimum<'_, K, P, V, S>> {
        let root = self.pool.root()?;
        Some(Minimum {
            held: Held::of(self, root.slot()),
        })
    }
}

impl<K, P: Ord, V, S: Store<Option<Link>>> Minimum<'_, K, P, V, S> {
    pub fn slot(&self) -> NonZero<u32> {
        self.held.slot()
    }

    pub fn get(&self) -> &Node<K, P, V> {
        self.held.get()
    }

    pub fn into_inner(self) -> Node<K, P, V> {
        let root = self.held.slot();
        self.held.owner.cut(Listed::new(root));
        self.held.owner.pool.pull(root, 0)
    }

    pub fn replace(self, record: Node<K, P, V>) -> Node<K, P, V> {
        let root = self.held.slot();
        self.held.owner.cut(Listed::new(root));
        let old = self.held.owner.pool.swap(root, record);
        Occupied::bind(self.held.owner, Live::new(root));
        old
    }
}

impl<K, P: Ord, V, S> Occupied<'_, Ranked<K, P, V>, S> {
    pub fn set(&mut self, rank: P) {
        self.pool.set(Live::new(self.slot()), rank);
    }
}

impl<K, P: Ord, V, S> Held<'_, Table<Ranked<K, P, V>, S>> {
    pub fn set(&mut self, rank: P) {
        self.owner.pool.set(Live::new(self.slot), rank);
    }
}

const _: () = {
    type Cells = Box<[Option<Link>]>;
    assert!(
        size_of::<Minimum<'_, u32, u32, (), Cells>>()
            == size_of::<Held<'_, Table<Ranked<u32, u32, ()>, Cells>>>()
    );
    assert!(size_of::<cell::Cell<NonZero<u32>>>() == size_of::<u32>());
    assert!(size_of::<Seat<Node<u32, u32, ()>>>() == 4 * size_of::<u32>());
};
