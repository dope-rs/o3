use crate::{
    depot::{
        self,
        queue::{
            group::{self, Row, drain::Drain, sealed::trees},
            indexed::slab,
        },
    },
    mem::slot,
};

/// A resolved record retained under its drain's exclusive loan.
pub struct Item<'a, 'b, V, const LANES: usize> {
    pub(in crate::depot::queue::group::drain) drain: &'a mut Drain<'b, V, LANES>,
    pub(in crate::depot::queue::group::drain) entry: trees::Node<group::EntryTag>,
}

impl<'a, V, const LANES: usize> Item<'a, '_, V, LANES> {
    pub fn get(&self) -> &V {
        let pair = (&self.drain.ledger.entries, self.entry.index());
        let live = unsafe { Row::initialized(pair) };
        &depot::raw::Project::project(live).0
    }

    pub fn remove(self) -> slot::Occupied<'a, V> {
        let Self { drain, entry } = self;
        let pair = (&mut drain.ledger.entries, entry.index());
        let live = unsafe { Row::initialized(pair) };
        let (value, links) = slab::Drain::withdraw(depot::raw::Project::project(live)).split();
        drain
            .ledger
            .map
            .detach::<false>(&drain.owner, drain.lane, links.into_inner().next);
        value
    }
}
