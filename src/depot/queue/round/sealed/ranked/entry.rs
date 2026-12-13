use crate::depot::{
    self,
    queue::{
        At, Attach, Ring,
        indexed::fifo::Membership,
        links::{self, Index},
        round::sealed::ranked::{Policy, Position, Table, planes::Order},
    },
};

#[derive(Clone, Copy)]
pub(super) enum Pick {
    Pinned,
    Cycle,
    Rank,
}

pub struct Entry<'a, T, P: Policy, S = ()> {
    pub(super) table: &'a Table<T, P, S>,
    pub(super) index: Index,
    pub(super) pick: Pick,
}

impl<T, P: Policy, S> Copy for Entry<'_, T, P, S> {}

impl<T, P: Policy, S> Clone for Entry<'_, T, P, S> {
    fn clone(&self) -> Self {
        *self
    }
}

pub struct Remaining<'a, T, P: Policy, S> {
    table: &'a Table<T, P, S>,
    next: Option<Index>,
    stop: Option<Index>,
    left: u32,
}

impl<'a, T, P: Policy, S> Entry<'a, T, P, S> {
    fn update<const ADD: bool>(
        self,
        head: &links::raw::Cycle,
        hooks: &(impl depot::raw::Hooks + ?Sized),
        known: bool,
    ) {
        let index = self.index;
        let hook = unsafe { hooks.hook_raw(index) };
        if !known && index.is_linked(hook) == ADD {
            return;
        }
        if ADD {
            let vacant = unsafe { At::new(hook, index) }.claim_hook();
            links::raw::Cycle::insert::<0>(Attach((head, hooks), vacant));
        } else {
            links::raw::Cycle::remove(Ring::<_, false>(head, hooks, index));
        }
    }

    pub fn row(&self) -> &'a depot::raw::Node<T> {
        unsafe { self.table.values.add(self.index.get()).as_ref() }
    }

    pub const fn owner(&self) -> &'a Table<T, P, S> {
        self.table
    }

    pub fn insert(self, depth: usize) {
        let order = &self.table.order;
        if let Some(ranks) = order.ranks()
            && let Membership::Linked = ranks.insert::<true>(Position(self.index), depth)
        {
            return;
        }
        if let Some(ring) = order.cycle() {
            self.update::<true>(&ring.head, ring, P::RANKED);
        }
    }

    pub fn reweight(self, depth: usize) {
        if let Some(ranks) = self.table.order.ranks() {
            ranks.insert::<false>(Position(self.index), depth);
        }
    }

    pub fn remove(self) {
        let order = &self.table.order;
        if let Some(ranks) = order.ranks()
            && let Membership::Detached = ranks.remove(Position(self.index))
        {
            return;
        }
        if let Some(ring) = order.cycle() {
            self.update::<false>(&ring.head, ring, P::RANKED);
        }
    }

    pub fn notify(self) {
        self.update::<true>(&self.table.pending, self.table.values(), false);
    }

    pub fn cancel(self) {
        self.update::<false>(&self.table.pending, self.table.values(), false);
    }

    pub fn finish(self, pending: bool) {
        let cycle = &self.table.pending;
        if cycle.first() != Some(self.index) {
            return;
        }
        let ring = Ring::<_, true>(cycle, self.table.values(), self.index);
        if pending {
            links::raw::Cycle::next(ring);
        } else {
            links::raw::Cycle::remove(ring);
        }
    }

    pub fn remaining(self) -> Remaining<'a, T, P, S> {
        let (next, stop) = match self.pick {
            Pick::Pinned => (None, None),
            Pick::Cycle => (None, Some(self.index)),
            Pick::Rank => {
                let next = self
                    .table
                    .order
                    .ranks()
                    .and_then(|ranks| ranks.following(Position(self.index)))
                    .flatten();
                (next, None)
            }
        };
        Remaining {
            table: self.table,
            next,
            stop,
            left: self.table.len - 1,
        }
    }
}

impl<'a, T, P: Policy, S> Iterator for Remaining<'a, T, P, S> {
    type Item = Entry<'a, T, P, S>;

    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        if self.stop.is_some() {
            let index = self.table.order.cycle()?.pick(self.stop)?;
            return Some(self.table.at(index, Pick::Pinned));
        }
        let index = self.next.take()?;
        self.next = self.table.order.ranks()?.following(Position(index))?;
        Some(self.table.at(index, Pick::Pinned))
    }
}
