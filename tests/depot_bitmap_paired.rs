pub mod common;

use std::{cell::Cell, num::NonZero};

use common::alloc::system::Tracker;
use o3::depot::{
    Bounds,
    index::bitmap::{Pair, Paired, Side},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn tracks_packed_sides() {
    let last = 1 + usize::BITS * (usize::BITS / 2);
    let capacity = NonZero::new(last).expect("capacity");
    let shape = Pair::new(capacity).shape();
    let bytes = (shape.bits() + 2 * shape.words()) * size_of::<usize>();
    let before = Tracker::begin();
    let set = Paired::try_new(capacity, Cell::new(1u8)).expect("set");
    let alloc = before.finish();
    assert_eq!((alloc.allocations, alloc.allocated_bytes), (1, bytes));
    let before = Tracker::begin();
    assert!(matches!(
        set.try_entry(capacity.saturating_add(1)),
        Err(Bounds { index, capacity }) if index == last as usize && index == capacity
    ));
    let first = set.try_entry(NonZero::<u32>::MIN).expect("first");
    let second = set
        .try_entry(NonZero::new(2).expect("two"))
        .expect("second");
    let tail = set.try_entry(capacity).expect("tail");
    first.insert(Side::A);
    first.insert(Side::B);
    second.insert(Side::B);
    tail.insert(Side::A);
    assert_eq!(set.take(Side::A), NonZero::new(1));
    first.insert(Side::A);
    assert_eq!(set.take(Side::A), Some(capacity));
    assert_eq!(set.take(Side::A), NonZero::new(1));
    assert!(set.is_empty(Side::A));
    assert!(second.remove() == Some(Side::B));
    assert!(second.remove().is_none());
    assert!(set.is_empty(Side::B));
    second.insert(Side::B);
    assert_eq!(set.take(Side::B), NonZero::new(2));
    first.insert(Side::B);
    assert_eq!(set.take(Side::B), NonZero::new(1));
    assert_eq!(set.take(Side::B), None);
    assert_eq!(set.state().get(), 1);
    before.finish().assert_idle();
}
