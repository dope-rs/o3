pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, num::NonZero, pin::Pin};

use common::{
    alloc::system::Tracker,
    buffer::provided::{Fixed, Item, scope::Scoped as _},
};
use o3::buffer::{self, storage::provided};

#[test]
fn preserves_returns() {
    let drops = Cell::new(Some(0));
    let capacity = NonZero::<u32>::MIN.saturating_add(1);
    let mut arena = provided::raw::Arena::<_, _, ()>::try_allocate(capacity)
        .expect("the two-slot fixed arena must allocate")
        .initialize(Fixed {
            len: 2,
            resident: NonZero::<u32>::MIN.saturating_add(3),
        });
    let first = Item::try_new(b"abcd", &drops).expect("fixture buffer must allocate");
    let pointer = first.bytes.as_ptr();
    let second = Item::try_new(b"wxyz", &drops).expect("fixture buffer must allocate");
    let ((), stats) = Tracker::activity(|| {
        arena.scope(Pin::new(&mut ()), |_, arena, _| {
            let left = arena
                .try_vacant()
                .expect("the first slot must be available");
            let right = arena.try_vacant().expect("second slot");
            assert!(matches!(arena.try_vacant(), Err(full) if full.capacity == capacity));
            drop(right);
            let right = arena
                .try_vacant()
                .expect("abandoned vacancy frees its slot");
            let (second, stats) = Tracker::activity(|| {
                // SAFETY: both four-byte items admit the context's two-byte projection.
                let (first, second) = unsafe {
                    (
                        buffer::raw::Fixed::insert(left, first),
                        buffer::raw::Fixed::insert(right, second),
                    )
                };
                assert_eq!(first.as_slice(), b"ab");
                assert_eq!(second.as_slice(), b"wx");
                assert!(matches!(arena.try_vacant(), Err(full) if full.capacity == capacity));
                drop(first);
                drop(second);
                assert!(arena.has_returned());
                assert!(matches!(arena.try_vacant(), Err(full) if full.capacity == capacity));
                let first = arena.pop_returned().expect("oldest return");
                assert_eq!(&*first.bytes, b"abcd");
                assert_eq!(first.bytes.as_ptr(), pointer);
                let vacant = arena.try_vacant().expect("reclaimed slot");
                // SAFETY: the returned item retains its original fixed layout.
                let reused = unsafe { buffer::raw::Fixed::insert(vacant, first) };
                assert_eq!(reused.as_slice(), b"ab");
                drop(reused);
                arena
                    .pop_returned()
                    .expect("the pending return precedes reuse")
            });
            assert_eq!(stats.allocations, 0);
            assert_eq!(stats.deallocations, 0);
            assert_eq!(&*second.bytes, b"wxyz");
            drop(second);
            assert_eq!(drops.get(), Some(1));
        })
    });
    assert_eq!(drops.get(), Some(2));
    assert_eq!(stats.allocations, 0);
    assert_eq!(stats.deallocations, 2);
    assert_eq!(arena.context().len, 2);
    let ((), stats) = Tracker::activity(|| drop(arena));
    assert_eq!(stats.allocations, 0);
    assert_eq!(stats.deallocations, 1);
}
