//! Exclusive resident capabilities for a fair set.

use std::convert::Infallible;

use crate::{
    alloc, depot,
    depot::{
        arena::slab::{self, key},
        capacity,
    },
};

mod sealed;
use sealed::order::Order;
pub use sealed::slots::{Entry, Idle, Occupied, Ready, State, Vacant};

type Physical<S, Tag, const MAX: u32> =
    depot::raw::Proof<(S, key::Handle<Tag, MAX>), capacity::Physical>;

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
    pub fn turn(&mut self) -> Option<Occupied<'_, T, Tag, Ready<true>, MAX>> {
        let (resident, order) = Order::first(self)?;
        let entry = slab::raw::Occupied::from_live::<Ready<true>>(resident);
        Some(Occupied::from_slot(entry.entry, order, Ready))
    }

    pub fn contains(proof: Physical<&Self, Tag, MAX>) -> bool {
        slab::raw::Position::try_from(Order::physical(proof)).is_ok()
    }

    pub fn try_entry(
        proof: Physical<&mut Self, Tag, MAX>,
    ) -> Result<Occupied<'_, T, Tag, (), MAX>, Rejected<Tag, MAX>> {
        let (physical, order) = Order::split(proof);
        let entry = slab::raw::Occupied::try_from(physical)?;
        Ok(Occupied::from_slot(entry.entry, order, ()))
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
