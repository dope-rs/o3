use std::{convert::Infallible, marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::map::keyed::{
        Dense,
        linked::{Link, Table},
        pool::{Allot, Gone, Live, Lodging, Permit, Pool, Room},
    },
};

pub struct Bonded<T, B> {
    rows: Dense<T>,
    bound: u32,
    brand: PhantomData<fn(B) -> B>,
}

impl<T, B: region::Brand> Bonded<T, B> {
    pub fn bond<S, const M: usize>(
        table: Table<Dense<T>, S, (), M>,
        _: region::Token<B>,
    ) -> Table<Self, S, (), M> {
        Table {
            pool: Self {
                bound: table.pool.extent().raw(),
                rows: table.pool,
                brand: PhantomData,
            },
            first: table.first,
            rest: table.rest,
            brand: PhantomData,
        }
    }

    pub fn rows(&self) -> &[T] {
        self.rows.rows()
    }

    pub(in crate::depot::map::keyed) fn grant(&mut self, _: Room<Self>) -> Permit<Self> {
        self.bound -= 1;
        Permit::new()
    }

    pub(in crate::depot::map::keyed) fn redeem(&mut self, _: Permit<Self>) -> Room<Self> {
        self.bound += 1;
        Room::new(unsafe { self.rows.next() })
    }
}

impl<T, B> Allot for Bonded<T, B> {
    fn room(&self) -> Option<NonZero<u32>> {
        self.rows.below(self.bound)
    }
}

impl<T, B> Pool for Bonded<T, B> {
    type Record = T;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.rows.limit()
    }

    fn fill(&mut self, room: Room<Self>, record: T) {
        self.rows.fill(Room::new(room.slot()), record);
    }

    fn live(&self, slot: Live<Self>) -> &T {
        self.rows.live(Live::new(slot.slot()))
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut T {
        self.rows.live_mut(Live::new(slot.slot()))
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let gone = self.rows.take(Live::new(slot.slot()));
        Gone {
            record: gone.record,
            moved: gone.moved,
        }
    }

    fn shed(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        self.rows.shed(Live::new(slot.slot()))
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        self.rows.seen(slot)
    }
}

const _: () = {
    type Plain<'id> = Bonded<Link, region::Identity<'id>>;
    assert!(size_of::<Permit<Plain<'_>>>() == 0);
    assert!(size_of::<Plain<'_>>() == size_of::<Dense<Link>>() + size_of::<usize>());
};
