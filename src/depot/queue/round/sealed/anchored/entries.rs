use std::pin::Pin;

use crate::{
    base::num::Step,
    depot::{
        arena::slab::{self, external},
        queue::{
            links::Index,
            round::sealed::anchored::{
                Peek,
                owners::{Lane, Owners},
            },
        },
    },
};

pub struct Grant<'a, T, G: Step, C, E = ()> {
    pub(super) slot: external::Grant<'a, T, G, (), 1, slab::Lazy>,
    pub(super) owners: &'a Owners<C, E>,
}

pub struct Reservation<'a, T, G: Step, C, E = ()> {
    slot: external::Grant<'a, T, G, (), 1, slab::Lazy>,
    lane: Lane<'a, C, E>,
}

pub struct Member<'a, T, G: Step, C, const DETACHED: bool, E = ()> {
    pub(super) slot: external::Anchored<'a, T, G>,
    pub(super) lane: Lane<'a, C, E>,
}

impl<'a, T, G: Step, C, E> Grant<'a, T, G, C, E> {
    pub fn lane(self, index: Index) -> Option<Reservation<'a, T, G, C, E>> {
        Some(Reservation {
            slot: self.slot,
            lane: self.owners.lane(index)?,
        })
    }
}

impl<'a, T, G: Step, C, E> Reservation<'a, T, G, C, E> {
    pub fn index(&self) -> Index {
        self.slot.index()
    }

    pub fn owners(&self) -> &'a Owners<C, E> {
        self.lane.owners
    }

    pub fn state(&self) -> &'a C {
        self.lane.state()
    }

    pub fn insert(self, value: T) -> (external::Key<G>, Member<'a, T, G, C, true, E>) {
        let (key, slot) = self.slot.insert(value);
        self.lane.install(slot.index());
        (
            key,
            Member {
                slot,
                lane: self.lane,
            },
        )
    }
}

impl<'a, T, G: Step, C, const DETACHED: bool, E> Member<'a, T, G, C, DETACHED, E> {
    pub fn value(&mut self) -> Pin<&mut T> {
        self.slot.value()
    }

    pub fn owners(&self) -> &'a Owners<C, E> {
        self.lane.owners
    }

    pub fn state(&self) -> &'a C {
        self.lane.state()
    }

    pub fn park(self) -> Member<'a, T, G, C, false, E> {
        Member {
            slot: self.slot,
            lane: self.lane,
        }
    }

    pub fn discard(self) {
        if !DETACHED {
            self.lane.unlink::<false>(self.slot.index());
        }
        self.slot.discard();
    }
}

impl<'a, T, G: Step, C, E> Member<'a, T, G, C, true, E> {
    pub fn enqueue(self) -> Member<'a, T, G, C, false, E> {
        self.lane.enqueue(self.slot.index());
        self.park()
    }
}

impl<T, G: Step, C, E> Member<'_, T, G, C, false, E> {
    pub fn select(&self, exact: Option<Index>) -> Option<Peek<'_, T, G, C, E>> {
        Peek::new(self.owners(), self.slot.core(), exact)
    }
}
