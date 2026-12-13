use std::marker;

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    depot::{
        self,
        arena::slab::{self, entries, key},
        capacity,
        index::Initialized,
        queue::{
            At, Attach, Ring, links, resident,
            round::set::{Physical, Set},
        },
    },
};

type Head<'a, T, Tag, const MAX: u32> =
    depot::raw::Proof<(&'a mut slab::Store<T, Tag, MAX>, links::Index), Initialized<Ready<true>>>;

pub(in crate::depot::queue::round::set) struct Order<Tag> {
    storage: array::raw::Block<depot::raw::Node<()>, capacity::Count, links::raw::Cycle>,
    confined: marker::PhantomData<(ThreadBound, key::Handle<Tag>)>,
}

impl<Tag> Order<Tag> {
    pub(in crate::depot::queue::round::set) fn physical<T, const MAX: u32>(
        proof: Physical<&Set<T, Tag, MAX>, Tag, MAX>,
    ) -> Physical<&slab::Store<T, Tag, MAX>, Tag, MAX> {
        let (set, key) = proof.into_inner();
        // SAFETY: the set's physical extent is precisely its resident store's extent.
        unsafe { depot::raw::Proof::physical(&set.values, key) }
    }

    pub(in crate::depot::queue::round::set) fn split<T, const MAX: u32>(
        proof: Physical<&mut Set<T, Tag, MAX>, Tag, MAX>,
    ) -> (Physical<&mut slab::Store<T, Tag, MAX>, Tag, MAX>, &Self) {
        let (set, key) = proof.into_inner();
        // SAFETY: the exclusive resident store and immutable schedule are disjoint fields of this exact set.
        (
            unsafe { depot::raw::Proof::physical(&mut set.values, key) },
            &set.order,
        )
    }

    pub(in crate::depot::queue::round::set) fn first<T, const MAX: u32>(
        set: &mut Set<T, Tag, MAX>,
    ) -> Option<(Head<'_, T, Tag, MAX>, &Self)> {
        let index = set.order.storage.state().first()?;
        // SAFETY: this scheduled head is live in the original exclusively borrowed set.
        let resident = unsafe { depot::raw::Proof::initialized((&mut set.values, index)) };
        Some((resident, &set.order))
    }

    pub(in crate::depot::queue::round::set) fn try_new(
        count: capacity::Count,
    ) -> Result<Self, alloc::Error> {
        let block = array::raw::Block::try_new(count, links::raw::Cycle::new())?;
        Ok(Self {
            storage: resident::seed::<false, (), _>(array::raw::Fill::new(block)),
            confined: marker::PhantomData,
        })
    }
}

/// One independently borrowed physical resident.
pub enum Entry<'a, T, Tag = (), const MAX: u32 = { u32::MAX }> {
    Vacant(Vacant<'a, T, Tag, MAX>),
    Occupied(Occupied<'a, T, Tag, (), MAX>),
}

/// The resident's membership, retained until its consuming transition.
pub enum State<'a, T, Tag = (), const MAX: u32 = { u32::MAX }> {
    Idle(Occupied<'a, T, Tag, Idle, MAX>),
    Ready(Occupied<'a, T, Tag, Ready, MAX>),
}

/// One reserved physical slot that cannot yet appear in the schedule.
pub struct Vacant<'a, T, Tag = (), const MAX: u32 = { u32::MAX }> {
    pub(in crate::depot::queue::round::set) entry:
        slab::raw::Entry<'a, T, MAX, entries::Exclusive, 1, slab::Heap, false, false>,
    pub(in crate::depot::queue::round::set) order: &'a Order<Tag>,
}

impl<'a, T, Tag, const MAX: u32> Vacant<'a, T, Tag, MAX> {
    pub fn insert(self, value: T) -> Occupied<'a, T, Tag, Idle, MAX> {
        Occupied::from_slot(self.entry.install(value), self.order, Idle)
    }
}

/// One occupied resident retaining its exact order and exclusive slot loan.
pub struct Occupied<'a, T, Tag = (), P = (), const MAX: u32 = { u32::MAX }> {
    entry: slab::raw::Entry<'a, T, MAX, entries::Exclusive, 1, slab::Heap, true, false>,
    order: &'a Order<Tag>,
    phase: P,
}

fn phase<'a, T, Tag, P, Q, const MAX: u32>(
    slot: Occupied<'a, T, Tag, P, MAX>,
    phase: Q,
) -> Occupied<'a, T, Tag, Q, MAX> {
    Occupied::from_slot(slot.entry, slot.order, phase)
}

impl<'a, T, Tag, P, const MAX: u32> Occupied<'a, T, Tag, P, MAX> {
    pub(in crate::depot::queue::round::set) fn from_slot(
        entry: slab::raw::Entry<'a, T, MAX, entries::Exclusive, 1, slab::Heap, true, false>,
        order: &'a Order<Tag>,
        phase: P,
    ) -> Self {
        Self {
            entry,
            order,
            phase,
        }
    }

    pub(in crate::depot) fn hook(&self) -> &links::Hook {
        links::Index::resolve(unsafe { At::new(self.order.storage.as_ref(), self.index()) }).hook()
    }

    pub fn index(&self) -> links::Index {
        self.entry.index()
    }

    pub fn key(&self) -> key::Handle<Tag, MAX> {
        key::Handle::new(self.entry.index().raw(), self.entry.generation())
    }

    pub fn get(&self) -> &T {
        self.entry.value()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.entry.value_mut()
    }

    pub fn into_mut(self) -> &'a mut T {
        self.entry.into_mut()
    }
}

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, (), MAX> {
    pub fn try_reuse(self) -> Result<Occupied<'a, T, Tag, key::Generation<MAX>, MAX>, Self> {
        match self.entry.generation().checked_add(1) {
            Some(next) => Ok(phase(self, next)),
            None => Err(self),
        }
    }

    pub fn state(self) -> State<'a, T, Tag, MAX> {
        if self.index().is_linked(self.hook()) {
            State::Ready(phase(self, Ready))
        } else {
            State::Idle(phase(self, Idle))
        }
    }
}

/// An occupied resident proved absent from its owner's schedule.
#[derive(Debug)]
pub struct Idle;

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, Idle, MAX> {
    pub fn insert(self) -> Occupied<'a, T, Tag, Ready, MAX> {
        let storage = &self.order.storage;
        let vacant = unsafe { At::new(storage.as_ref(), self.index()) }.claim();
        links::raw::Cycle::insert::<0>(Attach((storage.state(), storage.as_ref()), vacant));
        phase(self, Ready)
    }

    pub fn discard(self) {
        self.entry.issue();
    }

    /// Consumes this exact resident's occupied, unscheduled source plane.
    pub fn from_live(
        live: depot::raw::Proof<(&'a mut Set<T, Tag, MAX>, links::Index), Initialized<Self>>,
    ) -> Self {
        let (source, index) = live.into_inner();
        // SAFETY: this proof retains the occupied, idle slot in its original exclusive set.
        let resident = unsafe { depot::raw::Proof::initialized((&mut source.values, index)) };
        let entry = slab::raw::Occupied::from_live::<Idle>(resident);
        Self::from_slot(entry.entry, &source.order, Idle)
    }
}

/// An occupied resident proved present in its owner's schedule.
#[derive(Debug)]
pub struct Ready<const FRONT: bool = false>;

fn ring<'a, T, Tag, const FRONT: bool, const MAX: u32>(
    slot: &Occupied<'a, T, Tag, Ready<FRONT>, MAX>,
) -> Ring<'a, [depot::raw::Node<()>], FRONT> {
    let storage = &slot.order.storage;
    Ring(storage.state(), storage.as_ref(), slot.index())
}

impl<'a, T, Tag, const FRONT: bool, const MAX: u32> Occupied<'a, T, Tag, Ready<FRONT>, MAX> {
    pub fn remove(self) -> Occupied<'a, T, Tag, Idle, MAX> {
        links::raw::Cycle::remove(ring(&self));
        phase(self, Idle)
    }
}

impl<T, Tag, const MAX: u32> Occupied<'_, T, Tag, Ready, MAX> {
    pub fn requeue(self) -> Self {
        links::raw::Cycle::requeue(ring(&self));
        self
    }
}

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, Ready<true>, MAX> {
    pub fn advance(self) -> &'a mut T {
        links::raw::Cycle::next(ring(&self));
        self.into_mut()
    }
}

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, key::Generation<MAX>, MAX> {
    pub fn replace(mut self, value: T) -> (Occupied<'a, T, Tag, (), MAX>, T) {
        let prior = self.entry.replace(self.phase, value);
        (phase(self, ()), prior)
    }
}

const _: () = {
    assert!(size_of::<depot::raw::Node<()>>() == 2 * size_of::<u32>());
    assert!(size_of::<Order<()>>() == 2 * size_of::<usize>());
};
