use std::cell;

use crate::buffer::pool::owners::Free;

#[repr(C, align(8))]
pub(in crate::buffer::pool) struct Header<K = super::Plain> {
    /// Free slot count while attached, negated occupied count after detachment.
    pub(super) balance: cell::Cell<i64>,
    pub(super) free: Free,
    pub(super) shape: super::Shape<K>,
}

impl<K: crate::buffer::raw::Backing> Header<K> {
    pub(super) const fn new(shape: super::Shape<K>) -> Self {
        let slots = shape.slots();
        Self {
            balance: cell::Cell::new(slots as i64),
            free: Free::new(slots),
            shape,
        }
    }

    pub(super) fn is_detached(&self) -> bool {
        self.balance.get() < 0
    }
}

const _: () = {
    assert!(size_of::<Header>() == 32);
    assert!(size_of::<Header<super::Resident<'static>>>() == 32);
    assert!(align_of::<Header>() == 8);
    assert!(align_of::<Header>() >= align_of::<super::raw::Slot>());
    assert!(align_of::<Header>() >= align_of::<super::raw::Slot<super::Resident<'static>>>());
    assert!(align_of::<Header>() >= align_of::<super::Accounts>());
    assert!(
        size_of::<super::raw::Slot<super::Resident<'static>>>()
            .is_multiple_of(align_of::<super::Accounts>())
    );
    assert!(size_of::<super::Accounts>().is_multiple_of(align_of::<super::Account>()));
};
