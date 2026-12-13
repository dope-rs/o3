pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, num::NonZero};

use common::{alloc::system::Tracker, buffer::provided::Item};
use o3::buffer::storage::provided;
use o3::buffer::storage::provided::Arenas as _;

#[test]
fn preserves_returns() {
    let drops = Cell::new(Some(0));
    let capacity = NonZero::<u32>::MIN.saturating_add(1);
    let mut arena = provided::raw::Arena::<Item>::try_allocate(capacity)
        .expect("two slots")
        .initialize(());
    let first = Item::try_new(b"abcd", &drops).expect("fixture buffer must allocate");
    let pointer = first.bytes.as_ptr();
    let second = Item::try_new(b"wxyz", &drops).expect("fixture buffer must allocate");
    let ((), counts) = Tracker::counts(|| {
        arena.scope(&mut (), |_, provided::Roots(arena), _| {
            drop(arena.vacant().expect("initial slot"));
            let left = arena.vacant().expect("first slot");
            let right = arena.vacant().expect("second slot");
            assert!(arena.vacant().is_none());
            drop(right);
            let right = arena.vacant().expect("abandoned vacancy");
            let measured = Tracker::begin();
            let first = left.try_insert(first, 4).expect("first item");
            let second = right.try_insert(second, 4).expect("second item");
            drop(first);
            drop(second);
            assert!(arena.has_returned());
            assert!(arena.vacant().is_none());
            let first = arena.pop_returned().expect("oldest return");
            assert_eq!(&*first.bytes, b"abcd");
            assert_eq!(first.bytes.as_ptr(), pointer);
            let vacant = arena.vacant().expect("reclaimed slot");
            drop(vacant.try_insert(first, 4).expect("reuse"));
            let second = arena.pop_returned().expect("pending return before reuse");
            measured.finish().assert_idle();
            assert_eq!(&*second.bytes, b"wxyz");
            drop(second);
            assert_eq!(drops.get(), Some(1));
        })
    });
    assert_eq!(drops.get(), Some(2));
    assert_eq!(counts, [0, 2]);
    assert_eq!(Tracker::counts(|| drop(arena)).1, [0, 1]);
}
