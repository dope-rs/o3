use std::ptr;

use o3::depot::{
    array::Index,
    queue::group::{self, Ledger},
};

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
        self.iter_owner(owner, lane).next()
    }

    fn pop_front(&mut self, lane: Index<LANES>, owner: u64) -> Option<V> {
        let front = self.front(lane).map(ptr::from_ref)?;
        assert_eq!(self.get(owner, lane).map(ptr::from_ref), Some(front));
        self.bind_front(lane).map(group::Front::remove)
    }
}
