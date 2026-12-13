pub mod common;

use common::Order;
use o3::depot;
use std::{cell::Cell, mem, ptr};

#[test]
fn retains_placement() {
    let order = Cell::new(Some(0));
    let nodes = depot::raw::Arena::<(Order<'_>, u32), (), false>::try_new(1).expect("slot");
    let live = unsafe { nodes.reserve() }.insert((Order(&order, 1), 0));
    let original = ptr::from_ref(live.get()).cast::<()>();
    let (first, seat) = live.take_with(Order(&order, 3));
    let placed = seat.place(first);
    assert_eq!(ptr::from_ref(placed.get()).cast::<()>(), original);
    let (first, seat) = placed.take();
    drop(first);
    drop(seat.place(Order(&order, 2)));
    assert_eq!(order.get(), Some(123));

    let live = unsafe { nodes.reserve() }.insert((Order(&order, 4), 1));
    let (value, seat) = live.take_with(Order(&order, 5));
    let (value, held) = seat.place(value).into_parts();
    let live = unsafe { nodes.reserve() }.insert((Order(&order, 6), 2));
    drop(value);
    drop(held);
    let (value, seat) = live.take_with(Order(&order, 7));
    drop(value);
    mem::forget(seat.place(0_u8));
    drop(nodes);
    assert_eq!(order.get(), Some(123456));
}
