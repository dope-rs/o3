use std::{cell::Cell, rc::Rc};

use o3::depot::{
    arena::pool::{self, recycle},
    capacity::Count,
};
use o3::mem;

pub mod common;

use common::depot::arena::pool::Occupant;

#[test]
fn fills_then_recycles() {
    let drops = Cell::new(Some(0));
    let pool =
        Rc::new(recycle::Store::<mem::raw::Storage<_, u8>>::try_new(Count::new(1)).expect("pool"));
    let mut slot = pool.take().expect("slot");
    *slot.get_mut().get_mut().metadata_mut() = 7;
    let mut live = pool::raw::Filled::new(
        slot,
        Occupant {
            pool: Rc::downgrade(&pool),
            value: 1,
            drops: &drops,
        },
    );
    live.value += 1;
    assert_eq!(live.value, 2);
    assert_eq!(*live.metadata(), 7);
    assert!(pool.take().is_none());
    let slot = live.clear();
    assert_eq!(drops.get(), Some(1));
    assert!(pool.take().is_none());
    drop(pool::raw::Filled::new(
        slot,
        Occupant {
            pool: Rc::downgrade(&pool),
            value: 3,
            drops: &drops,
        },
    ));
    let slot = pool.take().expect("recycled");
    assert!(slot.get().get_ref().get().is_none());
    assert_eq!(*slot.get().get_ref().metadata(), 7);
    assert_eq!(drops.get(), Some(2));
}
