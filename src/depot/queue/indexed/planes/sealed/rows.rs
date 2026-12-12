use std::{convert::Infallible, mem, num::NonZero};

use crate::{
    alloc,
    depot::{
        map::{
            self,
            keyed::{
                Cell, Homes, Store,
                linked,
                pool::{
                    Gone, Held, Live, Lodging, Named, Outside, Planned, Pool, Room, Split, Steady,
                },
            },
        },
        queue::{
            indexed::{Membership, fifo::store},
            links,
        },
    },
};

pub struct Rows<R, const N: usize> {
    nodes: store::Store<(), mem::MaybeUninit<R>, N>,
}

pub struct Side<'a, R, const N: usize>(store::Entry<'a, (), mem::MaybeUninit<R>, N>);

pub struct Head<V, const Q: usize>(V);

pub trait Front<P: Pool, S, B, const M: usize> {
    fn front<const Q: usize>(&mut self) -> Option<Head<Held<'_, linked::Table<P, S, B, M>>, Q>>;
}

impl<V, const Q: usize> Head<V, Q> {
    pub const fn get(&self) -> &V {
        &self.0
    }

    pub fn into_inner(self) -> V {
        self.0
    }
}

impl<R, const N: usize> Rows<R, N> {
    pub fn is_empty<const Q: usize>(&self) -> bool {
        self.nodes.queue::<Q>().is_empty()
    }

    pub fn front<const Q: usize>(&self) -> Option<&R> {
        let head = self.nodes.queue::<Q>().head()?;
        Some(unsafe { head.state().assume_init_ref() })
    }

    fn row(&self, slot: Live<Self>) -> store::Entry<'_, (), mem::MaybeUninit<R>, N> {
        unsafe { store::Entry::at(&self.nodes, links::Index::from(slot.slot())) }
    }

    fn listed(&self, slot: NonZero<u32>) -> Option<bool> {
        let row = self.nodes.get(links::Index::from(slot).get())?;
        Some(row.is_linked::<0>())
    }
}

impl<R, const N: usize> Pool for Rows<R, N> {
    type Record = R;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.nodes.capacity()
    }

    fn fill(&mut self, room: Room<Self>, record: R) {
        let index = links::Index::from(room.slot());
        unsafe {
            self.nodes
                .resident_ptr(index)
                .write(mem::MaybeUninit::new(record));
            store::Entry::at(&self.nodes, index).write_back::<0, false>(());
        }
    }

    fn live(&self, slot: Live<Self>) -> &R {
        unsafe { self.row(slot).state().assume_init_ref() }
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut R {
        let index = links::Index::from(slot.slot());
        unsafe { (*self.nodes.resident_ptr(index)).assume_init_mut() }
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let index = links::Index::from(slot.slot());
        unsafe { self.row(slot).release::<N>() };
        Gone {
            record: unsafe { self.nodes.resident_ptr(index).read().assume_init() },
            moved: None,
        }
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        match self.listed(slot) {
            Some(true) => Lodging::Listed,
            Some(false) | None => Lodging::Absent,
        }
    }
}

impl<R, const N: usize> Named for Rows<R, N> {
    fn named(&self, slot: NonZero<u32>) -> Result<map::Entry<(), ()>, Outside> {
        match self.listed(slot) {
            Some(true) => Ok(map::Entry::Occupied(())),
            Some(false) => Ok(map::Entry::Vacant(())),
            None => Err(Outside),
        }
    }
}

impl<R, const N: usize> Planned for Rows<R, N> {
    fn try_new(plan: map::Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            nodes: store::Store::try_count(plan.capacity())?,
        })
    }
}

impl<R, const N: usize> Steady for Rows<R, N> {}

impl<R, const N: usize> Split for Rows<R, N> {
    type Side<'a>
        = Side<'a, R, N>
    where
        Self: 'a;

    fn split(&mut self, slot: Live<Self>) -> (&mut R, Side<'_, R, N>) {
        let index = links::Index::from(slot.slot());
        let record = self.nodes.resident_ptr(index);
        let side = Side(unsafe { store::Entry::at(&self.nodes, index) });
        (unsafe { (*record).assume_init_mut() }, side)
    }
}

impl<'a, R, const N: usize> Side<'a, R, N> {
    pub fn plane<const Q: usize>(self) -> Membership<'a, (), mem::MaybeUninit<R>, N, Q> {
        const { assert!(Q > 0 && Q < N) };
        unsafe { self.0.classify::<Q>() }
    }
}

impl<R, S, B, const N: usize, const M: usize> Front<Rows<R, N>, S, B, M>
    for linked::Table<Rows<R, N>, S, B, M>
where
    R: Cell + Homes<M>,
    S: Store<Option<linked::Link>>,
{
    fn front<const Q: usize>(
        &mut self,
    ) -> Option<Head<Held<'_, linked::Table<Rows<R, N>, S, B, M>>, Q>> {
        let slot = self.pool().nodes.queue::<Q>().head()?.position().position();
        Some(Head(unsafe { linked::raw::Hold::hold(self, slot) }))
    }
}

impl<R, const N: usize> Drop for Rows<R, N> {
    fn drop(&mut self) {
        if !mem::needs_drop::<R>() {
            return;
        }
        let mut next = self.nodes.queue::<0>().chain().first();
        while let Some(index) = next {
            next = unsafe { store::Entry::at(&self.nodes, index) }.hooks()[0].next_index();
            unsafe { (*self.nodes.resident_ptr(index)).assume_init_drop() };
        }
    }
}
