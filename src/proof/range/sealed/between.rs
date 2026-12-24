use crate::proof::{self, capacity, range};
use std::num;

/// `L..=H`
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Between<const L: u64, const H: u64> {}

impl<const L: u64, const H: u64> proof::Decree for Between<L, H> {}
impl<const L: u64, const H: u64> range::Clause for Between<L, H> {
    const LOW: u64 = {
        assert!(L <= H, "a range that ends before it begins");
        L
    };
    const HIGH: u64 = H;
}

impl Between<1, { capacity::Radius::LIMIT }> {
    pub(in crate::proof) const fn paired(
        rows: range::Fitted<u32, capacity::Probing>,
    ) -> range::Fitted<num::NonZeroU32, Self> {
        use std::marker::PhantomData;
        let power = (rows.value * 2).next_power_of_two();
        range::Fitted {
            value: num::NonZeroU32::MIN.saturating_add(power - 1),
            _clause: PhantomData,
        }
    }
}
