pub mod common;

use common::Order;
use o3::{base::num::bounded::raw::NonZeroU32, depot::array::raw::Duplex};
use std::{cell::Cell, num::NonZero, ptr};

#[test]
fn admitted_positions() {
    let pool =
        Duplex::<(), u64>::try_new(NonZero::<usize>::MIN, NonZeroU32::exact::<3>()).expect("pool");
    let (_, mut slots) = pool.try_take(0).expect("index").expect("free");
    slots.entry(u64::MAX).err().expect("vacant").insert(7);
    let mut occupied = slots.entry(0).ok().expect("collision");
    let address = ptr::from_mut(occupied.get_mut());
    let (place, value) = occupied.take();
    assert_eq!(value, 7);
    place.insert(8);
    let next = slots.entry(3).ok().expect("reused").into_ref();
    assert!(ptr::eq(address, next));
    assert_eq!(*next, 8);
    assert_eq!(slots.get(1), None);
}

#[test]
fn sparse_release() {
    let order = Cell::new(Some(0));
    let pool =
        Duplex::<_, ()>::try_new(NonZero::<usize>::MIN, NonZeroU32::exact::<64>()).expect("pool");
    let (mut slots, _) = pool.try_take(0).expect("index").expect("free");
    for (index, digit) in [(63, 3), (0, 1), (27, 2)] {
        slots
            .entry(index)
            .err()
            .expect("vacant")
            .insert(Order(&order, digit));
    }
    assert!(slots.iter().map(|item| item.1).eq([1, 2, 3]));
    let first = slots.pop().expect("lowest");
    let second = slots.entry(27).ok().expect("middle").take().1;
    let claim = slots.into_claim();
    assert_eq!(order.get(), Some(3));
    drop((first, second, claim));
    assert_eq!(order.get(), Some(312));
}
