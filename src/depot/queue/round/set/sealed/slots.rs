use crate::depot::queue::round::set::Set;
use crate::depot::queue::round::set::sealed::order::Order;
use crate::depot::{
    self,
    arena::slab::{self, entries, key},
    index::Initialized,
    queue::links,
};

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
        let index = self.entry.index();
        // SAFETY: this capability exclusively owns a vacant hook in this exact order.
        unsafe {
            let vacant =
                links::raw::Detached::new(depot::raw::Hooks::hook_raw(self.order, index), index);
            self.order.storage.state().push(self.order, vacant);
        }
        self.phase(Ready)
    }

    pub fn discard(self) {
        self.entry.issue();
    }

    /// Consumes this exact resident's occupied, unscheduled source plane.
    pub fn from_live<C>(live: Admission<'a, T, Tag, MAX, C, Self>) -> (Self, C) {
        let ((source, context), key) = live.into_inner();
        // SAFETY: this proof retains the occupied, idle slot in its original exclusive set.
        let resident = unsafe {
            depot::raw::Proof::new((&mut source.values, links::Index::new_raw(key.index())))
        };
        let entry = slab::raw::Occupied::from_live::<Idle>(resident);
        (Self::from_slot(entry.entry, &source.order, Idle), context)
    }
}

/// Idle admission retains both the resident identity and the unscheduled owner phase.
type Admission<'a, T, Tag, const MAX: u32, C, P> =
    depot::raw::Proof<((&'a mut Set<T, Tag, MAX>, C), key::Handle<Tag, MAX>), Initialized<P>>;

/// An occupied resident proved present in its owner's schedule.
#[derive(Debug)]
pub struct Ready<const FRONT: bool = false>;

impl<'a, T, Tag, const FRONT: bool, const MAX: u32> Occupied<'a, T, Tag, Ready<FRONT>, MAX> {
    pub fn remove(self) -> Occupied<'a, T, Tag, Idle, MAX> {
        // SAFETY: the retained exclusive resident is linked in this exact order.
        unsafe {
            self.order
                .storage
                .state()
                .unlink::<FRONT, 0>(self.order, self.entry.index())
        };
        self.phase(Idle)
    }
}

impl<T, Tag, const MAX: u32> Occupied<'_, T, Tag, Ready, MAX> {
    pub fn requeue(self) -> Self {
        // SAFETY: the exclusive resident retains this member in its original ring.
        unsafe {
            self.order
                .storage
                .state()
                .requeue::<false, 0>(self.order, self.entry.index())
        };
        self
    }
}

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, Ready<true>, MAX> {
    pub fn advance(self) -> &'a mut T {
        // SAFETY: the joint owner's head cannot change during this exclusive loan.
        unsafe {
            self.order
                .storage
                .state()
                .advance(self.order, self.entry.index())
        };
        self.into_mut()
    }
}

impl<'a, T, Tag, const MAX: u32> Occupied<'a, T, Tag, key::Generation<MAX>, MAX> {
    pub fn replace(mut self, value: T) -> (Occupied<'a, T, Tag, (), MAX>, T) {
        let prior = self.entry.replace(self.phase, value);
        (self.phase(()), prior)
    }
}
