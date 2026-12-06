use std::num::NonZero;

use crate::depot::{array::Index, capacity::Shortage, queue::group};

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
        group::raw::Entry::new(self, owners)
    }
}
