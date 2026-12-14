use std::num::NonZero;

use crate::{
    alloc,
    depot::{
        self,
        arena::slab::Lodged,
        capacity,
        map::{
            Plan,
            keyed::{
                Cell, Slab, Store,
                pool::{
                    Allot, Cut, Gone, Held, Listed, Live, Lodging, Owner, Park, Planned, Pool,
                    Room, Split, Steady,
                },
                ring::Serial,
                spool::{Spool, Tie},
            },
        },
        queue::links::{self, Hook, Index},
    },
};

type Rows<T, M> = Slab<(T, Hook), (), 1, true, M>;

type Table<T, M, X, K, F, S> = Spool<Queued<T, M, X>, K, F, S>;

pub struct Queued<T, M: Copy + Eq, X> {
    rows: Rows<T, M>,
    queue: links::raw::Chain,
    pub side: X,
}

impl<T, M: Copy + Eq, X> Queued<T, M, X> {
    pub fn try_new(plan: Plan, side: X) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Slab::try_new(plan)?,
            queue: links::raw::Chain::new(),
            side,
        })
    }

    pub fn len(&self) -> capacity::Count {
        self.rows.rows().len()
    }

    pub fn push_back<K, F, S: Store<Option<Tie<K>>>>(held: &mut Held<'_, Table<T, M, X, K, F, S>>) {
        let pool = held.pool();
        let index = Index::from(held.slot);
        let hook = &pool.rows.live(Live::new(held.slot)).1;
        if !index.is_linked(hook) {
            unsafe { pool.queue.link_back::<0, _>(pool, index, hook) };
        }
    }

    pub fn retire<K, F, S>(held: Held<'_, Table<T, M, X, K, F, S>, false>)
    where
        K: Cell + Serial + for<'a> From<&'a T>,
        F: Store<Option<Tie<K>>>,
        S: Store<Option<Tie<K>>>,
    {
        held.owner.pool_mut().rows.shed(Live::new(held.slot));
    }

    fn detach<const KEEP: bool>(
        &self,
        slot: Live<Self>,
        next: Option<NonZero<u32>>,
    ) -> Live<Rows<T, M>> {
        let index = Index::from(slot.slot());
        let hook = &self.rows.live(Live::new(slot.slot())).1;
        if index.is_linked(hook) {
            unsafe { self.queue.detach_hook::<false, 0, _>(self, index, hook) };
            if KEEP {
                hook.previous.set(index.raw());
            }
        }
        if KEEP {
            hook.next.set(Index::encode(next.map(Index::from)));
        }
        Live::new(slot.slot())
    }
}

unsafe impl<T, M: Copy + Eq, X> depot::raw::Hooks for Queued<T, M, X> {
    unsafe fn hook_raw(&self, index: Index) -> &Hook {
        &self.rows.live(Live::new(index.position())).1
    }
}

impl<T, M: Copy + Eq, X> Steady for Queued<T, M, X> {}

impl<T, M: Copy + Eq, X> Allot for Queued<T, M, X> {
    fn room(&self) -> Option<NonZero<u32>> {
        self.rows.room()
    }
}

impl<T, M: Copy + Eq, X> Split for Queued<T, M, X> {
    type Side<'a>
        = &'a mut X
    where
        Self: 'a;

    fn split(&mut self, slot: Live<Self>) -> (&mut T, &mut X) {
        let row = &mut self.rows.live_mut(Live::new(slot.slot())).0;
        (row, &mut self.side)
    }
}

impl<T, M: Copy + Eq, X> Pool for Queued<T, M, X> {
    type Record = T;
    type Mark = (M, Option<NonZero<u32>>);

    fn limit(&self) -> usize {
        self.rows.limit()
    }

    fn fill(room: Room<'_, Self>, record: T) {
        let (owner, slot) = room.into_parts();
        let hook = Hook::new(Index::from(slot));
        Slab::fill(Room::new(&mut owner.rows, slot), (record, hook));
    }

    fn live(&self, slot: Live<Self>) -> &T {
        &self.rows.live(Live::new(slot.slot())).0
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut T {
        &mut self.rows.live_mut(Live::new(slot.slot())).0
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let slot = self.detach::<false>(slot, None);
        Gone {
            record: self.rows.take(slot).record.0,
            moved: None,
        }
    }

    fn shed(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        let slot = self.detach::<false>(slot, None);
        self.rows.shed(slot)
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging<Self::Mark> {
        match self.rows.rows().lodged(Index::from(slot).raw()) {
            Some(Lodged::Occupied(_)) => Lodging::Listed,
            Some(Lodged::Parked((_, hook), mark)) => {
                Lodging::Parked((mark, hook.next_index().map(Index::position)))
            }
            None => Lodging::Absent,
        }
    }

    fn listed(&self, slot: NonZero<u32>) -> Option<Listed<Self>> {
        Some(Listed::new(self.rows.listed(slot)?.slot()))
    }
}

impl<T, M: Copy + Eq, X> Park for Queued<T, M, X> {
    fn park(&mut self, slot: Live<Self>, (mark, next): Self::Mark) {
        let slot = self.detach::<true>(slot, next);
        self.rows.park(slot, mark);
    }

    fn list(&mut self, slot: Live<Self>) {
        self.rows
            .live(Live::new(slot.slot()))
            .1
            .next
            .set(Index::END);
        self.rows.list(Live::new(slot.slot()));
    }

    fn set(&mut self, slot: Live<Self>, (mark, next): Self::Mark) {
        let hook = &self.rows.live(Live::new(slot.slot())).1;
        hook.next.set(Index::encode(next.map(Index::from)));
        self.rows.set(Live::new(slot.slot()), mark);
    }
}

impl<T, M: Copy + Eq, X, K, F, S: Store<Option<Tie<K>>>> Table<T, M, X, K, F, S> {
    pub fn pop_front(&mut self) -> Option<Held<'_, Self>> {
        let pool = Owner::pool(self);
        let index = pool.queue.first()?;
        unsafe { depot::raw::Hooks::detach::<true>(pool, &pool.queue, index) }.idle();
        Some(Held::of(self, index.position()))
    }
}
