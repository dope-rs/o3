pub mod common;

use common::Order;
use o3::depot;
use std::{cell::Cell, ptr};

#[test]
fn inserts_or_refunds() {
    let drops = Cell::new(Some(0));
    let arena = depot::raw::Arena::<(Order<'_>, Order<'_>)>::try_new(1).expect("one row");
    let row = arena.vacant().expect("first grant");
    let failed = row.try_insert(Order(&drops, 2), |field| {
        let _first = field.insert(Order(&drops, 1));
        Err(7)
    });
    assert_eq!(failed.err(), Some(7));
    assert_eq!(drops.get(), Some(12));
    let row = arena.vacant().expect("refunded");
    let mut address = ptr::null();
    let live = row
        .try_insert(Order(&drops, 4), |mut field| {
            address = field.as_mut_ptr().cast_const();
            Ok::<_, ()>(field.insert(Order(&drops, 3)))
        })
        .expect("published");
    assert!(ptr::eq(address, &live.get().0));
    assert_eq!(live.get().1.1, 4);
    drop(live);
    assert_eq!(drops.get(), Some(1234));
    assert_eq!(arena.available(), 1);
}
