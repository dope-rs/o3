//! Exclusive resident capabilities for a fair set.

use std::convert::Infallible;

use crate::{
    alloc, depot,
    depot::{
        arena::slab::{self, entries, key},
        capacity,
        index::Initialized,
        queue::links,
    },
};

mod order;
pub(super) use order::Order;

type Rejected<Tag, const MAX: u32> = (
    key::Handle<Tag, MAX>,
    key::Observation<MAX, Infallible, (), Infallible>,
);

/// Generation-addressed residents and their insertion-ordered fair schedule.
pub struct Set<T, Tag = (), const MAX: u32 = { u32::MAX }> {
    values: slab::Store<T, Tag, MAX>,
    order: Order<Tag>,
}

impl<T, Tag, const MAX: u32> Set<T, Tag, MAX> {
    pub fn try_new(count: capacity::Count) -> Result<Self, alloc::Error> {
        Ok(Self {
            values: slab::Store::try_new(count)?,
            order: Order::try_new(count)?,
        })
    }

    pub fn len(&self) -> capacity::Count {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.len() == capacity::Count::EMPTY
    }

    /// Borrows every resident, including values currently outside the schedule.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.values.values()
    }

    pub fn try_vacant(&mut self) -> Result<Vacant<'_, T, Tag, MAX>, slab::Vacancy> {
        Ok(Vacant {
            entry: slab::raw::Vacant::try_new(&mut self.values)?.entry,
            order: &self.order,
        })
    }

    /// Borrows each usable resident once; other entries cannot change its membership.
    pub fn entries(&mut self) -> impl Iterator<Item = Entry<'_, T, Tag, MAX>> {
        let order = &self.order;
        self.values.entries().map(move |entry| match entry {
            slab::Entry::Vacant(entry) => Entry::Vacant(Vacant {
                entry: entry.entry,
                order,
            }),
            slab::Entry::Occupied(entry) => {
                Entry::Occupied(Occupied::from_slot(entry.entry, order, ()))
            }
        })
    }

    /// Acquires the scheduled resident directly from this owner's live head.
    pub fn turn(&mut self) -> Option<Occupied<'_, T, Tag, Head, MAX>> {
        let index = self.order.ring().first()?;
        // SAFETY: the exclusive set loan retains its live, scheduled head.
        Some(unsafe { self.live(index, Head) })
    }

    /// # Safety
    /// The indexed resident is occupied in this set and satisfies the supplied schedule phase.
    unsafe fn live<P>(&mut self, index: links::Index, phase: P) -> Occupied<'_, T, Tag, P, MAX> {
        // SAFETY: this original exclusive set loan retains its initialized resident.
        let live = unsafe { depot::raw::Proof::new((&mut self.values, index)) };
        let entry = slab::raw::Occupied::from_live::<P>(live).entry;
        Occupied::from_slot(entry, &self.order, phase)
    }

    pub fn contains(
        proof: depot::raw::Proof<(&Self, key::Handle<Tag, MAX>), capacity::Physical>,
    ) -> bool {
        let (set, key) = proof.into_inner();
        slab::Store::contains(unsafe { depot::raw::Proof::new((&set.values, key)) })
    }

    pub fn try_entry(
        proof: depot::raw::Proof<(&mut Self, key::Handle<Tag, MAX>), capacity::Physical>,
    ) -> Result<Occupied<'_, T, Tag, (), MAX>, Rejected<Tag, MAX>> {
        let (set, key) = proof.into_inner();
        let entry = slab::raw::Occupied::try_from(unsafe {
            depot::raw::Proof::new((&mut set.values, key))
        })?;
        Ok(Occupied::from_slot(entry.entry, &set.order, ()))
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
    entry: slab::raw::Entry<'a, T, MAX, entries::Exclusive, 1, slab::Heap, false, false>,
    order: &'a Order<Tag>,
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

impl<'a, T, Tag, P, const MAX: u32> Occupied<'a, T, Tag, P, MAX> {
    fn from_slot(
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

    fn phase<Q>(self, phase: Q) -> Occupied<'a, T, Tag, Q, MAX> {
        Occupied::from_slot(self.entry, self.order, phase)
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
            Some(next) => Ok(self.phase(next)),
            None => Err(self),
        }
    }

    pub fn state(self) -> State<'a, T, Tag, MAX> {
        // SAFETY: this resident retains its original order and in-bounds hook.
        let index = self.entry.index();
        let hook = unsafe { depot::raw::Hooks::hook_raw(self.order, index) };
        if index.is_linked(hook) {
            State::Ready(self.phase(Ready))
        } else {
            State::Idle(self.phase(Idle))
        }
    }
}

/// An occupied resident proved absent from its owner's schedule.
#[derive(Debug)]
pub struct Idle;

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, Idle, MAX> {
    pub fn insert(self) -> Occupied<'a, T, Tag, Ready, MAX> {
        // SAFETY: this capability exclusively owns a vacant hook in this exact order.
        unsafe { self.order.ring().push(self.order, self.entry.index()) };
        self.phase(Ready)
    }

    pub fn discard(self) {
        self.entry.issue();
    }

    /// Consumes this exact resident's occupied, unscheduled source plane.
    pub fn from_live<C>(live: Admission<'a, T, Tag, MAX, C, Self>) -> (Self, C) {
        let ((source, context), key) = live.into_inner();
        // SAFETY: the proof retains the unscheduled resident and the exclusive set loan.
        (
            unsafe { source.live(links::Index::new_usize(key.index() as usize), Idle) },
            context,
        )
    }
}

/// Idle admission retains both the resident identity and the unscheduled owner phase.
type Admission<'a, T, Tag, const MAX: u32, C, P> =
    depot::raw::Proof<((&'a mut Set<T, Tag, MAX>, C), key::Handle<Tag, MAX>), Initialized<P>>;

/// An occupied resident proved present in its owner's schedule.
#[derive(Debug)]
pub struct Ready;

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, Ready, MAX> {
    pub fn remove(self) -> Occupied<'a, T, Tag, Idle, MAX> {
        // SAFETY: the retained exclusive resident is linked in this exact order.
        unsafe {
            self.order
                .ring()
                .unlink::<false, 0>(self.order, self.entry.index())
        };
        self.phase(Idle)
    }

    pub fn requeue(self) -> Self {
        // SAFETY: the exclusive resident retains this member in its original ring.
        unsafe {
            self.order
                .ring()
                .requeue::<false, 0>(self.order, self.entry.index())
        };
        self
    }
}

/// The exclusively borrowed resident at this owner's current fair turn.
#[derive(Debug)]
pub struct Head;

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, Head, MAX> {
    pub fn advance(self) -> &'a mut T {
        // SAFETY: the joint owner's head cannot change during this exclusive loan.
        unsafe { self.order.ring().advance(self.order, self.entry.index()) };
        self.into_mut()
    }

    pub fn remove(self) -> Occupied<'a, T, Tag, Idle, MAX> {
        // SAFETY: this retained resident is the live front of this exact order.
        unsafe {
            self.order
                .ring()
                .unlink::<true, 0>(self.order, self.entry.index())
        };
        self.phase(Idle)
    }
}

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, key::Generation<MAX>, MAX> {
    pub fn replace(mut self, value: T) -> (Occupied<'a, T, Tag, (), MAX>, T) {
        let prior = self.entry.replace(self.phase, value);
        (self.phase(()), prior)
    }
}

const _: () = {
    let _: [(); size_of::<Set<()>>()] = [(); size_of::<slab::Store<()>>() + 2 * size_of::<usize>()];
    let _: [(); size_of::<Set<u64>>()] = [(); 6 * size_of::<usize>()];
    let _: [(); size_of::<Option<Set<()>>>()] = [(); size_of::<Set<()>>()];
    type Member<'a> = Occupied<'a, ()>;
    type Reusable<'a> = Occupied<'a, (), (), key::Generation<{ u32::MAX }>>;
    let _: [(); size_of::<Member>()] = [(); 3 * size_of::<usize>()];
    let _: [(); size_of::<Option<Member>>()] = [(); size_of::<Member>()];
    let _: [(); size_of::<Reusable>()] = [(); 4 * size_of::<usize>()];
    let _: [(); size_of::<Option<Reusable>>()] = [(); size_of::<Reusable>()];
};
