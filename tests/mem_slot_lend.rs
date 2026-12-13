pub mod common;

use common::{Counted, Projection};
use o3::mem::{raw::Storage, slot::Lend};
use std::{cell::Cell, ptr};

#[test]
fn conditional_view() {
    let (drops, calls) = (Cell::new(Some(0)), Cell::new(Some(0)));
    let mut storage = Storage::new(());
    for data in [Ok(31), Err(79)] {
        let row = storage.insert(Projection {
            drops: Counted(&drops),
            calls: &calls,
            data,
        });
        let address = row.get().data.as_ref().ok().map(ptr::from_ref);
        let view = Projection::try_lend(row);
        assert_eq!(view.copied(), data);
        if let Ok(value) = view {
            assert_eq!(address, Some(ptr::from_ref(value)));
            assert_eq!((calls.get(), drops.get()), (Some(1), Some(0)));
        }
    }
    assert!(storage.get().is_none());
    assert_eq!((calls.get(), drops.get()), (Some(2), Some(2)));
}
