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
                    Room, Sided, Steady,
                },
                ring::Serial,
                spool::{Spool, Tie},
            },
        },
        queue::links::{self, Hook, Index},
    },
};

type Rows<T, M> = Slab<(T, Hook), (), 1, true, M>;

type Table<T, M, X, K, F, S> = Spool<Sided<Queued<T, M>, X>, K, F, S>;

pub struct Queued<T, M: Copy + Eq> {
    rows: Rows<T, M>,
    queue: links::raw::Chain,
}

impl<T, M: Copy + Eq> Planned for Queued<T, M> {
    fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Slab::try_new(plan)?,
            queue: links::raw::Chain::new(),
        })
    }
}

impl<T, M: Copy + Eq> Queued<T, M> {
    pub fn len(&self) -> capacity::Count {
        self.rows.rows().len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.rows().is_empty()
    }

    pub fn push_back<X, K, F, S: Store<Option<Tie<K>>>>(
        held: &mut Held<'_, Table<T, M, X, K, F, S>>,
    ) {
        let pool = &held.pool().pool;
        let index = Index::from(held.slot);
        let hook = &pool.rows.live(Live::new(held.slot)).1;
        if !index.is_linked(hook) {
            unsafe { pool.queue.link_back::<0, _>(pool, index, hook) };
        }
    }

    pub fn retire<X, K, F, S>(held: Held<'_, Table<T, M, X, K, F, S>, false>)
    where
        K: Cell + Serial + Eq,
        F: Store<Option<Tie<K>>>,
        S: Store<Option<Tie<K>>>,
    {
        held.owner.pool_mut().pool.rows.shed(Live::new(held.slot));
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

unsafe impl<T, M: Copy + Eq> depot::raw::Hooks for Queued<T, M> {
    unsafe fn hook_raw(&self, index: Index) -> &Hook {
        &self.rows.live(Live::new(index.position())).1
    }
}

impl<T, M: Copy + Eq> Steady for Queued<T, M> {}

impl<T, M: Copy + Eq> Allot for Queued<T, M> {
    fn room(&self) -> Option<NonZero<u32>> {
        self.rows.room()
    }
}

impl<T, M: Copy + Eq> Pool for Queued<T, M> {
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

impl<T, M: Copy + Eq> Park for Queued<T, M> {
    fn mark(&self, slot: Live<Self>) -> Option<Self::Mark> {
        let mark = self.rows.mark(Live::new(slot.slot()))?;
        let hook = &self.rows.live(Live::new(slot.slot())).1;
        Some((mark, hook.next_index().map(Index::position)))
    }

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
        let pool = &Owner::pool(self).pool;
        let index = pool.queue.first()?;
        unsafe { depot::raw::Hooks::detach::<true>(pool, &pool.queue, index) }.idle();
        Some(Held::of(self, index.position()))
    }
}
