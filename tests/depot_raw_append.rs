use std::{cell::Cell, num::NonZero, ptr};

use o3::{
    base::cell::region,
    depot::{self, queue::resident},
};

pub mod common;
use common::Order;

#[test]
fn retains_published_rows() {
    let order = Cell::new(Some(0));
    region::Seed::scope(&mut (), |root, _| {
        let (root, seed) = root.split();
        let mut token = root.token();
        let limit = NonZero::new(3).expect("capacity");
        let (domain, plan) = depot::raw::Domain::new(limit, seed);
        assert_eq!(domain.heads().capacity(), limit);
        let lanes = resident::Lanes::try_new(1, domain).expect("lanes");
        let table = depot::raw::Table::try_new(plan).expect("rows");
        assert!(table.vacant(&mut token).is_some());
        let first = table
            .vacant(&mut token)
            .expect("first")
            .insert(Order(&order, 1));
        let head = table.bucket(u32::MAX);
        head.set(Some(first.index));
        assert!(table.bucket(2).get().is_none());
        let next = table.vacant(&mut token).expect("second");
        let index = table.bucket(3).get().expect("collision");
        assert!(ptr::eq(table.get(index), first));
        next.insert(Order(&order, 2));
        let last = table
            .vacant(&mut token)
            .expect("third")
            .insert(Order(&order, 3));
        assert!(table.vacant(&mut token).is_none());
        let mut slot = resident::Lease::new();
        resident::raw::View::published(&lanes, last.index)
            .try_keep(&mut slot, 11)
            .expect("register");
        for (index, expected) in [(first.index, None), (last.index, Some(11))] {
            assert_eq!(
                resident::raw::View::published(&lanes, index).take_one(),
                expected
            );
        }
        assert_eq!(first.value.1, 1);
        assert_eq!(order.get(), Some(0));
    });
    assert_eq!(order.get(), Some(123));
}
