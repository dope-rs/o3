use std::ptr;

use crate::depot::{self, heap};

pub(super) unsafe fn take<T>(values: ptr::NonNull<T>, spot: u32) -> T {
    unsafe { values.add(spot as usize).read() }
}

pub(super) unsafe fn mark<K: depot::raw::Address>(spots: ptr::NonNull<u32>, key: K, spot: u32) {
    unsafe { spots.add(key.index()).write(spot) };
}

pub(super) unsafe fn place<K: depot::raw::Address, P, const INDEXED: bool>(
    view: &heap::raw::View<'_, K, P, INDEXED>,
    spot: u32,
    value: (K, P),
) {
    unsafe {
        mark(view.spots, value.0, spot);
        view.values.add(spot as usize).write(value);
    }
}
