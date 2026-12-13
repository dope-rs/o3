pub mod common;

use std::{cell::Cell, ptr};

use common::{Counted, mem::Sink};
use o3::mem::{self, Lease};

#[test]
fn recovers_then_discards() {
    let drops = Cell::new(Some(0));
    let rejected = mem::Rejected::new(Some(Counted(&drops)), 7u8);
    assert_eq!(drops.get(), Some(0));
    let (owner, error) = rejected.into_parts();
    assert_eq!(error, 7);
    assert_eq!(drops.get(), Some(0));
    let rejected = mem::Rejected::new(owner.expect("retained owner"), 9u8);
    assert_eq!(rejected.discard(), 9);
    assert_eq!(drops.get(), Some(1));
    let width = size_of::<mem::Rejected<&(), usize>>();
    assert_eq!(width, 2 * size_of::<usize>());
    assert_eq!(size_of::<Option<mem::Rejected<&(), usize>>>(), width);
}

#[test]
fn returns_or_disarms() {
    let slot = Cell::new(None);
    let lease = Lease::open(Sink(&slot), 7);
    assert!(ptr::eq(lease.sink().0, &slot));
    assert_eq!(*lease.item(), 7);
    assert_eq!(size_of_val(&lease), size_of::<(Sink<'_>, u8)>());
    let (sink, item) = lease.into_parts();
    assert!(ptr::eq(sink.0, &slot));
    assert_eq!(item, 7);
    assert_eq!(slot.get(), None);
    {
        let lease = Lease::new(sink, item);
        assert_eq!(lease.item(), &7);
    }
    assert_eq!(slot.get(), Some(7));
}
