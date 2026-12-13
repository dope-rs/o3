use std::{cell, ptr};

use crate::depot::{
    map::keyed::exact::{self, phase},
    queue::{indexed::lanes::entry, links},
};

impl entry::raw::Phase for phase::Occupied {
    fn vacate<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: entry::raw::Seat<'a, K, V, N, Self>,
    ) -> entry::raw::Seat<'a, K, V, N, phase::Vacant> {
        super::unlink(&seat);
        seat.into_uninit()
    }

    unsafe fn publish<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: entry::raw::Seat<'a, K, V, N, Self>,
    ) -> entry::raw::Seat<'a, K, V, N, phase::Occupied> {
        seat
    }
}

impl entry::raw::Phase for phase::Vacant {
    fn vacate<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: entry::raw::Seat<'a, K, V, N, Self>,
    ) -> entry::raw::Seat<'a, K, V, N, phase::Vacant> {
        seat
    }

    unsafe fn publish<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: entry::raw::Seat<'a, K, V, N, Self>,
    ) -> entry::raw::Seat<'a, K, V, N, phase::Occupied> {
        let index = seat.position();
        let node = seat.as_ptr();
        unsafe {
            ptr::addr_of_mut!((*node).lane).write(cell::Cell::new(None));
            ptr::addr_of_mut!((*node).hook).write(links::Hook::new(index));
            exact::Slot::assume_init(crate::depot::raw::Proof::initialized(seat))
        }
    }
}
