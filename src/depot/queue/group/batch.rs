use std::{mem::MaybeUninit, num::NonZero};

use crate::{
    depot::{array::Index, capacity::Shortage, queue::group},
    mem::slot,
};

/// N slots admitted before any value is accepted.
pub struct Batch<'a, V, const LANES: usize, const N: usize> {
    pub(super) ledger: &'a mut group::Ledger<V, LANES>,
}

impl<'a, V, const LANES: usize, const N: usize> Batch<'a, V, LANES, N> {
    pub fn new(ledger: &'a mut group::Ledger<V, LANES>) -> Result<Self, group::Error<LANES>> {
        let free = ledger.available();
        if let Some(count) = NonZero::new(N)
            && count.get() > free
        {
            return Err(group::Error::Entries(Shortage {
                requested: count,
                available: free,
            }));
        }
        Ok(Self { ledger })
    }

    /// Resolves every owner before accepting any value.
    pub fn bind(
        self,
        owners: [(Index<LANES>, u64); N],
    ) -> Result<group::raw::Entry<'a, V, LANES, N>, group::Error<LANES>> {
        self.bind_in(slot::raw::Vacant::new(&mut MaybeUninit::uninit()), owners)
            .map(slot::Occupied::into_inner)
    }

    /// Initializes the reservation at its destination. One owner binds the whole batch.
    pub fn bind_in<'s, const K: usize>(
        self,
        out: slot::raw::Vacant<'s, group::raw::Entry<'a, V, LANES, N, K>>,
        owners: [(Index<LANES>, u64); K],
    ) -> Result<slot::Occupied<'s, group::raw::Entry<'a, V, LANES, N, K>>, group::Error<LANES>>
    {
        group::raw::Entry::bind(out, self.ledger, owners)
    }
}
