pub(super) mod entry;
pub(super) mod fill;
pub(super) mod trees;

use std::ptr;

use crate::{depot::queue::group, mem::slot};

pub(super) fn take<V, const LANES: usize>(
    slot: group::Record<'_, V, LANES>,
) -> slot::Occupied<'_, V> {
    let row = slot.value().cast::<group::Stored<V>>();
    slot.forget();
    unsafe { slot::raw::Adopt::occupied(ptr::addr_of_mut!((*row).0)) }
}
