use std::ptr;

use o3::{
    alloc,
    depot::{
        array::Index,
        capacity::Count,
        queue::group::{self, Ledger, capacity, drain::Drain},
    },
};

pub trait Singletons: Sized {
    fn try_seed(capacity: u32, keys: &[u64]) -> Result<Self, alloc::Error>;
    fn check_only(&self, key: u64);
    fn drain_only(&mut self, key: u64) -> Option<u64>;
}

impl Singletons for Ledger<u64, 1> {
    fn try_seed(capacity: u32, keys: &[u64]) -> Result<Self, alloc::Error> {
        let mut ledger = Self::try_new(capacity::Count::new(Count::new(capacity)))?;
        for &key in keys {
            assert!(ledger.push_back(Index::at::<0>(), key, key).is_ok());
        }
        Ok(ledger)
    }

    fn check_only(&self, key: u64) {
        assert!(
            self.owner(key)
                .is_some_and(|owner| owner.iter(Index::at::<0>()).eq([&key]))
        );
    }

    fn drain_only(&mut self, key: u64) -> Option<u64> {
        let mut drain = Drain::new(self, key, Index::at::<0>())?;
        let value = drain.next_entry()?.remove().into_inner();
        assert!(drain.next_entry().is_none());
        Some(value)
    }
}

pub trait Owned<V, const LANES: usize> {
    fn push_back(
        &mut self,
        lane: Index<LANES>,
        owner: u64,
        value: V,
    ) -> Result<(), group::Error<LANES>>;

    fn get(&self, owner: u64, lane: Index<LANES>) -> Option<&V>;

    fn pop_front(&mut self, lane: Index<LANES>, owner: u64) -> Option<V>;
}

impl<V, const LANES: usize> Owned<V, LANES> for Ledger<V, LANES> {
    fn push_back(
        &mut self,
        lane: Index<LANES>,
        owner: u64,
        value: V,
    ) -> Result<(), group::Error<LANES>> {
        group::Batch::new(self)?
            .bind([(lane, owner)])?
            .insert([value], [[]]);
        Ok(())
    }

    fn get(&self, owner: u64, lane: Index<LANES>) -> Option<&V> {
        self.owner(owner)?.iter(lane).next()
    }

    fn pop_front(&mut self, lane: Index<LANES>, owner: u64) -> Option<V> {
        let front = self.front(lane).map(ptr::from_ref)?;
        assert_eq!(self.get(owner, lane).map(ptr::from_ref), Some(front));
        self.bind_front(lane).map(group::Front::remove)
    }
}
