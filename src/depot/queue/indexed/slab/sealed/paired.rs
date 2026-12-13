use std::{
    cell::Cell,
    mem::{needs_drop, replace},
    num::NonZero,
    task::Poll,
};

use crate::{
    alloc::{self, Global},
    base::{cell, num::bounded},
    depot::{
        self,
        arena::slab::{self, entries, key},
        capacity, index,
        queue::{links, tagged},
    },
    mem::{self, lease::Open},
};

type Key<Tag> = key::Handle<Tag, { u32::MAX }, bounded::raw::U32<0, { u32::MAX - 1 }>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairError {
    Allocation(alloc::Error),
    Queue(tagged::Error),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict {
    Index(usize),
    Phase(cell::raw::Phase<key::Generation>),
}

pub struct Paired<Q, B: Copy, Tag, C, W: Copy, O> {
    table: Table<Q, B, Tag>,
    slots: Box<[cell::raw::Receipt<key::Generation, C, W, O>]>,
}

pub struct Vacancy<'a, Q, B: Copy, Tag, C, W: Copy, O> {
    slot: cell::raw::Reservation<'a, key::Generation, C, W, O>,
    table: &'a Table<Q, B, Tag>,
    free: slab::raw::Vacant<'a, Node<Q, B>, Tag, { u32::MAX }, entries::Interior, 1, true, true>,
}

pub struct Pending<'a, Q, B: Copy, Tag, C, W: Copy, O> {
    slot: Option<cell::raw::Lease<'a, key::Generation, C, W, O>>,
    table: &'a Table<Q, B, Tag>,
    key: Key<Tag>,
}

struct Held<'a, Q, B: Copy, Tag> {
    table: &'a Table<Q, B, Tag>,
    key: Key<Tag>,
}

pub struct Ticket<'a, Q, B: Copy, Tag>(mem::Lease<Held<'a, Q, B, Tag>, Open>);

impl<Q, B: Copy, Tag, C, W: Copy, O> Paired<Q, B, Tag, C, W, O> {
    pub fn try_new(capacity: capacity::Count) -> Result<Self, PairError> {
        const { assert!(!needs_drop::<Q>()) };
        let slots = Global
            .try_default(capacity.get())
            .map_err(PairError::Allocation)?;
        let table = Table::try_new(capacity).map_err(PairError::Queue)?;
        Ok(Self { table, slots })
    }

    pub fn capacity(&self) -> capacity::Count {
        capacity::Count::new(self.table.nodes.capacity() as u32)
    }

    pub fn is_full(&self) -> bool {
        self.table.nodes.is_full()
    }

    pub fn is_exhausted(&self) -> bool {
        self.table.nodes.capacity() != 0 && self.table.nodes.remaining() == capacity::Count::EMPTY
    }

    pub fn table(&self) -> &Table<Q, B, Tag> {
        &self.table
    }

    pub fn try_reserve(&self) -> Result<Vacancy<'_, Q, B, Tag, C, W, O>, slab::Vacancy> {
        let free = slab::raw::Vacant::try_from(&self.table.nodes)?.reserve();
        let slot = unsafe { self.slots.get_unchecked(free.index().get()).reserve() };
        Ok(Vacancy {
            slot,
            table: &self.table,
            free,
        })
    }

    pub fn take(&self) -> Option<(Key<Tag>, Q)> {
        let (key, mut row) = self.table.pop::<false>()?;
        self.table.clear(key);
        let State::Queued(plan) = replace(&mut row.get_mut().state, State::Issued) else {
            unreachable!("queued")
        };
        Some((key, plan))
    }

    pub fn try_settle(&self, key: Key<Tag>, outcome: O) -> Result<(C, Option<W>), (Conflict, O)> {
        let Some(slot) = self.slots.get(key.index().into_usize()) else {
            return Err((Conflict::Index(self.slots.len()), outcome));
        };
        match slot.try_settle(key.generation(), outcome) {
            Ok(prior) => Ok(prior),
            Err((phase, outcome)) => Err((Conflict::Phase(phase), outcome)),
        }
    }
}

impl<'a, Q, B: Copy, Tag, C, W: Copy, O> Pending<'a, Q, B, Tag, C, W, O> {
    pub fn poll(&mut self, wake: W) -> Poll<(O, Ticket<'a, Q, B, Tag>)> {
        let Some(slot) = self.slot.as_mut() else {
            return Poll::Pending;
        };
        let Poll::Ready(outcome) = slot.poll(wake) else {
            return Poll::Pending;
        };
        self.slot = None;
        Poll::Ready((outcome, Ticket(mem::Lease::open(self.held(), ()))))
    }

    pub fn cancel(mut self) -> Option<O> {
        let outcome = self.slot.take()?.cancel();
        self.held().finish(false);
        outcome
    }

    fn held(&self) -> Held<'a, Q, B, Tag> {
        Held {
            table: self.table,
            key: self.key,
        }
    }
}

impl<Q, B: Copy, Tag, C, W: Copy, O> Drop for Pending<'_, Q, B, Tag, C, W, O> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            slot.discard();
            self.held().finish(false);
        }
    }
}

impl<Q, B: Copy, Tag> mem::Return for Held<'_, Q, B, Tag> {
    type Item = ();

    fn return_item(self, _: ()) {
        self.finish(false);
    }
}

impl<Q, B: Copy, Tag> Ticket<'_, Q, B, Tag> {
    pub fn key(&self) -> Key<Tag> {
        self.0.sink().key
    }

    pub fn commit(self) {
        let (held, ()) = self.0.into_parts();
        held.finish(true);
    }
}

type Resident<'a, Q, B, Tag> =
    slab::raw::Occupied<'a, Node<Q, B>, Tag, { u32::MAX }, entries::Interior>;
type Lookup<Tag, T> = Result<T, mem::Rejected<Key<Tag>, key::Observation>>;

#[repr(u32)]
enum State<Q, B> {
    Queued(Q),
    Issued,
    Bound(B),
    Accepted(B),
    Active,
    Cancelled(B),
    Done,
}

pub struct Node<Q, B> {
    hook: tagged::raw::Hook,
    state: State<Q, B>,
}

pub struct Table<Q, B: Copy, Tag> {
    nodes: slab::Store<Node<Q, B>, Tag, { u32::MAX }, 1, entries::Interior>,
    heads: [links::raw::Chain; 2],
    deferred: Cell<Option<Key<Tag>>>,
}

impl<'a, Q, B: Copy, Tag, C, W: Copy, O> Vacancy<'a, Q, B, Tag, C, W, O> {
    pub fn publish(self, plan: Q, context: C, wake: Option<W>) -> Pending<'a, Q, B, Tag, C, W, O> {
        let Self { slot, table, free } = self;
        let index = free.index();
        let epoch = free.key().generation();
        let row = free.occupy(Node {
            hook: tagged::raw::Hook::new(index),
            state: State::Queued(plan),
        });
        unsafe {
            row.get()
                .hook
                .push::<false, _>(table, NonZero::<u32>::MAX, index)
        };
        Pending {
            slot: Some(slot.publish(epoch, context, wake)),
            table,
            key: key::Handle::from_index(bounded::raw::U32::from_one(index.position()), epoch),
        }
    }
}

unsafe impl<Q, B: Copy, Tag> depot::raw::TagStore for Table<Q, B, Tag> {
    type Head = links::raw::Chain;
    type Heads = [links::raw::Chain; 2];

    fn heads(&self) -> &Self::Heads {
        &self.heads
    }

    unsafe fn hook(&self, index: links::Index) -> &tagged::raw::Hook {
        unsafe {
            let node = depot::raw::Project::project(
                depot::raw::Proof::<_, index::Initialized<()>>::initialized((&self.nodes, index)),
            );
            &(*node).hook
        }
    }
}

impl<Q, B: Copy, Tag> Table<Q, B, Tag> {
    fn try_new(capacity: capacity::Count) -> Result<Self, tagged::Error> {
        let shape = tagged::Domain::<[links::raw::Chain; 2]>::try_from(capacity)?;
        Ok(Self {
            nodes: slab::Store::try_new(shape.capacity())?,
            heads: [const { links::raw::Chain::new() }; 2],
            deferred: Cell::new(None),
        })
    }

    pub fn has_cancel(&self) -> bool {
        self.heads[1].first().is_some()
    }

    pub fn is_deferred(&self) -> bool {
        self.deferred.get().is_some()
    }

    pub fn is_pending(&self) -> bool {
        self.heads[0].first().is_some()
    }

    fn clear(&self, key: Key<Tag>) {
        if self.deferred.get() == Some(key) {
            self.deferred.set(None);
        }
    }

    unsafe fn admit(&self, index: links::Index) -> Resident<'_, Q, B, Tag> {
        let live = unsafe {
            depot::raw::Proof::<_, index::Unborrowed<()>>::unborrowed(&self.nodes, index)
        };
        slab::raw::Occupied::from(live)
    }

    fn pop<const CANCELLED: bool>(&self) -> Option<(Key<Tag>, Resident<'_, Q, B, Tag>)> {
        let head = &self.heads[CANCELLED as usize];
        let index = head.first()?;
        let row = unsafe { self.admit(index) };
        unsafe {
            row.get().hook.unlink_head(
                self,
                const { NonZero::<u32>::MIN.saturating_add(u32::MAX - 1 - CANCELLED as u32) },
                head,
                index,
            );
        }
        let key = key::Handle::from_index(
            bounded::raw::U32::from_one(index.position()),
            row.key().generation(),
        );
        Some((key, row))
    }

    fn detach(&self, row: &Resident<'_, Q, B, Tag>, key: Key<Tag>) {
        let node = row.get();
        match node.state {
            State::Queued(_) => self.clear(key),
            State::Cancelled(_) => (),
            _ => return,
        }
        unsafe { node.hook.unlink(self, key.index().into()) };
    }

    fn try_issued(&self, key: Key<Tag>) -> Lookup<Tag, Resident<'_, Q, B, Tag>> {
        let row = slab::raw::Occupied::try_from((&self.nodes, key))?;
        if !matches!(row.get().state, State::Issued) {
            return Err(mem::Rejected::new(
                key,
                key::Observation::Busy {
                    actual: key.generation(),
                    borrow: (),
                },
            ));
        }
        Ok(row)
    }

    pub fn cancelled(&self) -> Option<(Key<Tag>, B)> {
        let (key, row) = self.pop::<true>()?;
        let State::Cancelled(binding) = row.get().state else {
            unreachable!("cancelled")
        };
        row.discard();
        Some((key, binding))
    }

    pub fn try_defer(&self, key: Key<Tag>, plan: Q) -> Lookup<Tag, ()> {
        let mut row = self.try_issued(key)?;
        row.get_mut().state = State::Queued(plan);
        self.deferred.set(Some(key));
        unsafe {
            row.get()
                .hook
                .push::<true, _>(self, NonZero::<u32>::MAX, key.index().into())
        };
        Ok(())
    }

    pub fn try_bind(&self, key: Key<Tag>, binding: B) -> Lookup<Tag, ()> {
        self.try_issued(key)?.get_mut().state = State::Bound(binding);
        Ok(())
    }

    pub fn try_accept(&self, key: Key<Tag>) -> Lookup<Tag, bool> {
        let mut row = slab::raw::Occupied::try_from((&self.nodes, key))?;
        let state = &mut row.get_mut().state;
        let State::Bound(binding) = state else {
            return Ok(false);
        };
        *state = State::Accepted(*binding);
        Ok(true)
    }

    pub fn try_detach(&self, key: Key<Tag>) -> Lookup<Tag, ()> {
        let mut row = slab::raw::Occupied::try_from((&self.nodes, key))?;
        self.detach(&row, key);
        if matches!(row.get().state, State::Active | State::Cancelled(_)) {
            row.discard();
        } else {
            row.get_mut().state = State::Done;
        }
        Ok(())
    }

    pub fn try_fail(&self, key: Key<Tag>) -> Lookup<Tag, bool> {
        let mut row = slab::raw::Occupied::try_from((&self.nodes, key))?;
        let state = &mut row.get_mut().state;
        Ok(match state {
            State::Cancelled(_) => {
                self.detach(&row, key);
                row.discard();
                false
            }
            State::Done => false,
            State::Issued | State::Bound(_) => {
                *state = State::Done;
                true
            }
            _ => true,
        })
    }

    pub fn try_close(&self, key: Key<Tag>) -> Lookup<Tag, bool> {
        let mut row = slab::raw::Occupied::try_from((&self.nodes, key))?;
        let state = &mut row.get_mut().state;
        if !matches!(state, State::Issued | State::Bound(_)) {
            return Ok(false);
        }
        *state = State::Done;
        Ok(true)
    }
}

impl<Q, B: Copy, Tag> Held<'_, Q, B, Tag> {
    fn finish(self, commit: bool) {
        let Self { table, key } = self;
        let index = key.index().into();
        let mut row = unsafe { table.admit(index) };
        let state = &mut row.get_mut().state;
        match state {
            State::Accepted(_) if commit => *state = State::Active,
            State::Bound(binding) | State::Accepted(binding) => {
                *state = State::Cancelled(*binding);
                unsafe {
                    row.get().hook.push::<false, _>(
                        table,
                        const { NonZero::<u32>::MIN.saturating_add(u32::MAX - 2) },
                        index,
                    );
                }
            }
            State::Queued(_) | State::Issued | State::Done => {
                table.detach(&row, key);
                row.discard();
            }
            State::Active | State::Cancelled(_) => unreachable!("pending"),
        }
    }
}
