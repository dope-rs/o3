pub mod common;

use common::{
    Counted,
    depot::map::{Aligned, Collision},
};
use o3::depot::map::{
    Plan,
    keyed::raw::{Conflict, Sparse},
};
use std::{cell::Cell, ptr};

#[test]
fn sparse_owners() {
    let calls = Cell::new(0);
    let drops = Cell::new(Some(0));
    let mut table = Sparse::try_new(Plan::fixed::<3>()).expect("three rows");
    let first = Collision(&calls, 1);
    let second = Collision(&calls, 2);
    let third = Collision(&calls, 3);
    let next = Collision(&calls, 4);
    assert!(table.get(first).is_none());
    assert_eq!(calls.get(), 0);
    for key in [first, second, third] {
        let value = (Aligned(key.1), Counted(&drops));
        table.try_insert(key, value).expect("free row");
    }
    assert_eq!(calls.get(), 3);
    {
        let refused = table.try_insert(first, (Aligned(10), Counted(&drops)));
        assert!(matches!(refused, Err(Conflict::Occupied((Aligned(10), _)))));
        let refused = table.try_insert(next, (Aligned(11), Counted(&drops)));
        assert!(matches!(refused, Err(Conflict::Full((Aligned(11), _)))));
    }
    assert_eq!(drops.get(), Some(2));
    assert_eq!(calls.get(), 5);
    let slot = ptr::from_ref(table.get(second).expect("second"));
    let survivor = ptr::from_ref(table.get(third).expect("third"));
    let retained = table.remove(first).expect("first");
    drop(table.remove(second).expect("second"));
    table
        .try_insert(next, (Aligned(4), Counted(&drops)))
        .expect("recycle");
    assert_eq!(ptr::from_ref(table.get(next).expect("next")), slot);
    let value = table.get_mut(third).expect("wrapped");
    assert_eq!(ptr::from_mut(value).cast_const(), survivor);
    value.0 = Aligned(5);
    assert_eq!(table.get(third).expect("third").0, Aligned(5));
    drop(table);
    assert_eq!(drops.get(), Some(5));
    drop(retained);
    assert_eq!(drops.get(), Some(6));
    let mut empty = Sparse::try_new(Plan::fixed::<0>()).expect("empty");
    let unit = Collision(&calls, ());
    let before = calls.get();
    assert_eq!(empty.remove(unit), None);
    assert!(matches!(
        empty.try_insert(unit, ()),
        Err(Conflict::Full(()))
    ));
    assert_eq!(calls.get(), before);
    let mut one = Sparse::try_new(Plan::fixed::<1>()).expect("unit");
    one.try_insert(unit, ()).expect("free");
    assert_eq!(one.remove(unit), Some(()));
}
