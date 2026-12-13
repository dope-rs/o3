use std::num::NonZero;

use crate::{
    alloc,
    depot::map::{
        Plan,
        keyed::pool::{
            Allot, Gone, Listed, Live, Lodging, Park, Planned, Pool, Room, Split, Steady,
        },
    },
};

pub struct Sided<P, X> {
    pub pool: P,
    pub side: X,
}

impl<P: Planned, X> Sided<P, X> {
    pub fn try_new(plan: Plan, side: X) -> Result<Self, alloc::Error> {
        Ok(Self {
            pool: P::try_new(plan)?,
            side,
        })
    }
}

impl<P: Pool, X> Pool for Sided<P, X> {
    type Record = P::Record;
    type Mark = P::Mark;

    fn limit(&self) -> usize {
        self.pool.limit()
    }

    fn fill(room: Room<'_, Self>, record: P::Record) {
        let (owner, slot) = room.into_parts();
        P::fill(Room::new(&mut owner.pool, slot), record);
    }

    fn live(&self, slot: Live<Self>) -> &P::Record {
        self.pool.live(Live::new(slot.slot()))
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut P::Record {
        self.pool.live_mut(Live::new(slot.slot()))
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let gone = self.pool.take(Live::new(slot.slot()));
        Gone {
            record: gone.record,
            moved: gone.moved,
        }
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging<P::Mark> {
        self.pool.seen(slot)
    }

    fn shed(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        self.pool.shed(Live::new(slot.slot()))
    }

    fn listed(&self, slot: NonZero<u32>) -> Option<Listed<Self>> {
        Some(Listed::new(self.pool.listed(slot)?.slot()))
    }
}

impl<P: Steady, X> Steady for Sided<P, X> {}

impl<P: Allot, X> Allot for Sided<P, X> {
    fn room(&self) -> Option<NonZero<u32>> {
        self.pool.room()
    }
}

impl<P: Park, X> Park for Sided<P, X> {
    fn mark(&self, slot: Live<Self>) -> Option<P::Mark> {
        self.pool.mark(Live::new(slot.slot()))
    }

    fn park(&mut self, slot: Live<Self>, mark: P::Mark) {
        self.pool.park(Live::new(slot.slot()), mark);
    }

    fn list(&mut self, slot: Live<Self>) {
        self.pool.list(Live::new(slot.slot()));
    }

    fn set(&mut self, slot: Live<Self>, mark: P::Mark) {
        self.pool.set(Live::new(slot.slot()), mark);
    }
}

impl<P: Pool, X> Split for Sided<P, X> {
    type Side<'a>
        = &'a mut X
    where
        Self: 'a;

    fn split(&mut self, slot: Live<Self>) -> (&mut P::Record, &mut X) {
        (self.pool.live_mut(Live::new(slot.slot())), &mut self.side)
    }
}
