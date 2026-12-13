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
    let ((), counts) = Tracker::counts(|| {
        arena.scope(Pin::new(&mut ()), |_, arena, _| {
            drop(arena.try_vacant().expect("initial slot"));
            let left = arena.try_vacant().expect("first slot");
            let right = arena.try_vacant().expect("second slot");
            assert!(matches!(arena.try_vacant(), Err(full) if full.capacity == capacity));
            drop(right);
            let right = arena.try_vacant().expect("abandoned vacancy");
            let measured = Tracker::begin();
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
            let second = arena.pop_returned().expect("pending return before reuse");
            measured.finish().assert_idle();
            assert_eq!(&*second.bytes, b"wxyz");
            drop(second);
            assert_eq!(drops.get(), Some(1));
        })
    });
    assert_eq!(drops.get(), Some(2));
    assert_eq!(counts, [0, 2]);
    assert_eq!(arena.context().len, 2);
    assert_eq!(Tracker::counts(|| drop(arena)).1, [0, 1]);
}
