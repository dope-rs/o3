use std::marker::PhantomData;

use crate::{
    alloc,
    base::cell::region,
    depot::{
        self,
        arena::slab::key,
        capacity,
        heap::{self, keyed},
        map::Entry,
        queue::{links, round::set},
    },
};

#[derive(Debug)]
pub enum FairError {
    Heap(heap::Error),
    Allocation(alloc::Error),
}

pub struct Fair<T, B>(set::Set<T, B>);

pub struct Priorities<P, B> {
    table: keyed::raw::Table<links::Index, P>,
    brand: PhantomData<*mut B>,
}

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Ticket<B>(key::Handle<B>);

pub struct Resident<'a, T, B, Q = ()>(set::Occupied<'a, T, B, Q>);

pub enum State<'a, T, B> {
    Ready(Resident<'a, T, B, set::Ready>),
    Idle(Resident<'a, T, B, set::Idle>),
    Waiting(Pending<'a, T, B>),
}

pub struct Pending<'a, T, B>(Resident<'a, T, B, set::Idle>);

type Scheduled<'a, T, B> = (Ticket<B>, set::Occupied<'a, T, B, set::Ready<true>>);
type Pair<T, P, B> = (Fair<T, B>, Priorities<P, B>);

impl<'id, T, Path> Fair<T, region::Identity<'id, 0, Path>> {
    pub fn try_new<P: Ord, N>(
        count: capacity::Count,
        _: region::Seed<'id, Path, N>,
    ) -> Result<Pair<T, P, region::Identity<'id, 0, Path>>, FairError> {
        let table = keyed::raw::Table::try_new(count).map_err(FairError::Heap)?;
        let records = set::Set::try_new(count).map_err(FairError::Allocation)?;
        Ok((
            Self(records),
            Priorities {
                table,
                brand: PhantomData,
            },
        ))
    }
}

impl<T, B> Fair<T, B> {
    pub fn len(&self) -> capacity::Count {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.0.values()
    }

    pub fn entries(
        &mut self,
    ) -> impl Iterator<Item = Entry<Resident<'_, T, B>, set::Vacant<'_, T, B>>> {
        self.0.entries().map(|entry| match entry {
            set::Entry::Occupied(entry) => Entry::Occupied(Resident(entry)),
            set::Entry::Vacant(entry) => Entry::Vacant(entry),
        })
    }

    pub fn contains(&self, ticket: Ticket<B>) -> bool {
        set::Set::contains(unsafe { depot::raw::Proof::physical(&self.0, ticket.0) })
    }

    pub fn entry(&mut self, ticket: Ticket<B>) -> Option<Resident<'_, T, B>> {
        let slot = unsafe { depot::raw::Proof::physical(&mut self.0, ticket.0) };
        set::Set::try_entry(slot).ok().map(Resident)
    }

    pub fn turn(&mut self) -> Option<Scheduled<'_, T, B>> {
        let entry = self.0.turn()?;
        Some((Ticket(entry.key()), entry))
    }
}

impl<B> Ticket<B> {
    pub const fn index(&self) -> u32 {
        self.0.index()
    }
}

impl<'a, T, B, Q> Resident<'a, T, B, Q> {
    pub fn get(&self) -> &T {
        self.0.get()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }

    pub fn into_mut(self) -> &'a mut T {
        self.0.into_mut()
    }

    fn is_waiting(&self) -> bool {
        self.0.hook().next.get() == self.0.index().raw()
    }

    fn cancel<P: Ord>(&mut self, queue: &mut Priorities<P, B>) {
        let index = self.0.index();
        let table = &mut queue.table;
        let position = unsafe { table.block.position(index) };
        table.row(index, position).remove();
        self.0.hook().next.set(links::Index::END);
    }
}

impl<'a, T, B> Resident<'a, T, B> {
    pub fn key(&self) -> Ticket<B> {
        Ticket(self.0.key())
    }

    pub fn try_reuse(self) -> Option<Resident<'a, T, B, key::Generation>> {
        self.0.try_reuse().ok().map(Resident)
    }

    pub fn state(self) -> State<'a, T, B> {
        match self.0.state() {
            set::State::Ready(entry) => State::Ready(Resident(entry)),
            set::State::Idle(entry) => {
                let slot = Resident(entry);
                if slot.is_waiting() {
                    State::Waiting(Pending(slot))
                } else {
                    State::Idle(slot)
                }
            }
        }
    }
}

impl<'a, T, B> Resident<'a, T, B, set::Ready> {
    pub fn remove(self) -> Resident<'a, T, B, set::Idle> {
        Resident(self.0.remove())
    }

    pub fn requeue(self) {
        self.0.requeue();
    }
}

impl<'a, T, B> Resident<'a, T, B, set::Idle> {
    pub fn defer<P: Ord>(self, queue: &mut Priorities<P, B>, priority: P) {
        let index = self.0.index();
        queue.table.row(index, ()).insert(priority);
        self.0.hook().next.set(index.raw());
    }

    pub fn into_inner(self) -> set::Occupied<'a, T, B, set::Idle> {
        self.0
    }
}

impl<'a, T, B> Pending<'a, T, B> {
    pub fn release<P: Ord>(
        mut self,
        queue: &mut Priorities<P, B>,
    ) -> set::Occupied<'a, T, B, set::Idle> {
        self.0.cancel(queue);
        self.0.into_inner()
    }
}

impl<T, B> Resident<'_, T, B, key::Generation> {
    pub fn replace<P: Ord>(mut self, value: T, queue: &mut Priorities<P, B>) -> T {
        if self.is_waiting() {
            self.cancel(queue);
        }
        let (entry, old) = self.0.replace(value);
        match entry.state() {
            set::State::Idle(entry) => entry.insert(),
            set::State::Ready(entry) => entry.requeue(),
        };
        old
    }
}

impl<P: Ord, B> Priorities<P, B> {
    pub fn first(&self) -> Option<&P> {
        Some(&self.table.first_ref()?.1)
    }

    pub fn pop_due<'a, T, N>(
        &mut self,
        records: &'a mut Fair<T, B>,
        now: N,
    ) -> Option<set::Occupied<'a, T, B, set::Idle>>
    where
        P: PartialOrd<N>,
    {
        let head = self
            .table
            .minimum()
            .filter(|head| head.priority() <= &now)?;
        let index = head.remove().0;
        let live = unsafe { depot::raw::Proof::initialized((&mut records.0, index)) };
        let entry = set::Occupied::from_live(live);
        entry.hook().next.set(links::Index::END);
        Some(entry)
    }
}
