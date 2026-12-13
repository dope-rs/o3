pub mod common;

use common::depot::map::{Query, Row, Select as _, Visits};
use o3::depot::{
    capacity::Full,
    map::{Plan, keyed::inline::Table},
};
use std::cell::Cell;

#[test]
fn bounds_raw_queries() {
    for (plan, width, clear) in [
        (Plan::fixed::<0>(), 0, false),
        (Plan::fixed::<0>(), 0, true),
        (Plan::fixed::<2>(), 2, false),
    ] {
        let mut table = Table::<Row<_>, _>::try_new(plan).expect("directory");
        for value in 0..width {
            let key = Query(1, value);
            let held = table
                .entry(key)
                .expect("room")
                .vacant()
                .expect("free")
                .insert(value);
            assert_eq!(held.get().value, value);
            assert_eq!(table.get(key).expect("retained").value, value);
        }
        if clear {
            table.clear();
        }
        let visits = Cell::new(0);
        assert!(table.get(Visits(&visits)).is_none());
        assert_eq!(visits.get(), width);
        assert!(matches!(table.entry(Query(1, width)), Err(Full)));
        if width != 0 {
            assert_eq!(table.get(Query(1, 1)).map(|r| r.value), Some(1));
            assert!(table.occupied(Query(1, 1)).is_some());
        }
    }
}
