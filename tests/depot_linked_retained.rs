pub mod common;

use common::Order;
use o3::{depot, mem::slot};
use std::{cell::Cell, mem::MaybeUninit, ptr};

#[test]
fn places_retained() {
    let order = Cell::new(Some(0));
    let nodes = depot::raw::Arena::<(Order<'_>, u32)>::try_new(1).expect("one node");
    let live = unsafe { nodes.reserve() }.insert((Order(&order, 1), 7));
    let mut place = MaybeUninit::uninit();
    let target = place.as_ptr();
    let retained = live.take_into(slot::Vacant::new(&mut place), Order(&order, 2));
    assert!(ptr::eq(target, &*retained));
    assert_eq!(retained.value().1, 1);
    let vacant = nodes.vacant().expect("returned source");
    drop(vacant.insert((Order(&order, 3), 0)));
    assert_eq!(order.get(), Some(3));
    drop(retained);
    assert_eq!(order.get(), Some(312));
}
