pub mod common;

use common::Order;
use o3::depot::{arena::pool::raw::Pairs, capacity::Count};
use std::{cell::Cell, ptr};

#[test]
fn retires_terminal() {
    let drops = Cell::new(Some(0));
    let pool = Pairs::try_new(Count::new(1)).expect("pool");
    let (observer, terminal) = pool.take().expect("slot").commit(Order(&drops, 1));
    let address = ptr::from_ref(&*observer);
    assert!(ptr::eq(&*observer, &*terminal));
    assert!(terminal.into_unique().is_none());
    assert!(pool.take().is_none());
    assert_eq!(observer.1, 1);
    drop(observer.into_unique().expect("observer"));
    assert_eq!(drops.get(), Some(1));

    let (observer, terminal) = pool.take().expect("reuse").commit(Order(&drops, 2));
    assert_eq!(ptr::from_ref(&*observer), address);
    assert!(observer.into_unique().is_none());
    assert!(pool.take().is_none());
    drop(pool);
    assert_eq!(terminal.1, 2);
    let mut last = terminal.into_unique().expect("terminal");
    last.1 = 3;
    drop(last);
    assert_eq!(drops.get(), Some(13));
}
