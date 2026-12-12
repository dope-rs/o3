use crate::{
    depot::{
        array::Index,
        queue::group::{
            self,
            sealed::{self, trees},
        },
    },
    mem::slot,
};

/// Retains the owner and its tree position throughout a partial drain.
pub struct Drain<'a, V, const LANES: usize> {
    ledger: &'a mut group::Ledger<V, LANES>,
    owner: trees::Node<trees::Tag>,
    branch: Option<group::Place>,
    lane: Index<LANES>,
}

/// A resolved record retained under its drain's exclusive loan.
pub struct Item<'a, 'b, V, const LANES: usize> {
    drain: &'a mut Drain<'b, V, LANES>,
    entry: trees::Node<group::EntryTag>,
}

impl<'a, V, const LANES: usize> Drain<'a, V, LANES> {
    pub fn new(
        ledger: &'a mut group::Ledger<V, LANES>,
        key: u64,
        lane: Index<LANES>,
    ) -> Option<Self> {
        let (owner, branch) = ledger.map.select(key, lane)?;
        Some(Self {
            ledger,
            owner,
            branch,
            lane,
        })
    }

    pub fn next_entry(&mut self) -> Option<Item<'_, 'a, V, LANES>> {
        let entry = self
            .lane
            .get(&self.ledger.map.get(&self.owner).heads)
            .as_ref()?;
        let entry = trees::Node::new(entry.index());
        Some(Item { drain: self, entry })
    }
}

impl<V, const LANES: usize> Drop for Drain<'_, V, LANES> {
    fn drop(&mut self) {
        self.ledger.map.prune_at(&self.owner, self.branch);
    }
}

impl<'a, V, const LANES: usize> Item<'a, '_, V, LANES> {
    pub fn get(&self) -> &V {
        &self.entry.bind(&self.drain.ledger.entries).0
    }

    pub fn remove(self) -> slot::Occupied<'a, V> {
        let drain = self.drain;
        let mut slot = self.entry.bind(&mut drain.ledger.entries).detach();
        let next = slot.as_mut().1.next.take();
        let value = sealed::take(slot);
        drain
            .ledger
            .map
            .get_mut(&drain.owner)
            .detach(drain.lane, next);
        *drain.lane.get_mut(&mut drain.ledger.lane_lengths) -= 1;
        value
    }
}

#[must_use = "dropping a clear discards the rows it still owns"]
pub struct Clear<'a, V>(group::Rows<'a, V>);

impl<'a, V> Clear<'a, V> {
    pub fn new(ledger: &'a mut group::Ledger<V, 1>) -> Self {
        ledger.map.clear();
        ledger.lane_lengths = [0];
        Self(ledger.entries.drain(Index::at::<0>()))
    }

    pub fn next_entry(&mut self) -> Option<slot::Occupied<'_, V>> {
        Some(self.0.next_entry()?.split().0)
    }
}

const _: () = {
    assert!(size_of::<Clear<'static, u64>>() == 2 * size_of::<usize>());
    assert!(size_of::<Drain<'static, u64, 2>>() == 3 * size_of::<usize>());
    assert!(size_of::<Item<'static, 'static, u64, 2>>() == 2 * size_of::<usize>());
};
