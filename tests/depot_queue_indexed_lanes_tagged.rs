pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use common::{alloc::system::Tracker, depot::queue::indexed::slab::layout::Aligned};
use o3::{
    alloc,
    depot::{
        capacity,
        queue::{indexed::lanes::runtime, tagged},
    },
};

#[test]
fn rejects_shape() {
    assert!(matches!(
        runtime::Fifo::<u8>::try_from(capacity::Count::MAX, capacity::Count::new(3)),
        Err(tagged::Error::Shape(tagged::shape::Error::Overlap {
            capacity: actual,
            lanes,
        })) if actual == capacity::Count::MAX && lanes == capacity::Count::new(3)
    ));
}

#[test]
fn failure_is_inert() {
    let (failed, activity) = Tracker::measure(|| {
        Tracker::fail_after(0, || {
            runtime::Fifo::<Aligned<'_>>::try_from(capacity::Count::new(3), capacity::Count::new(2))
        })
    });
    assert!(matches!(
        failed,
        Err(tagged::Error::Allocation(alloc::Error::Exhausted))
    ));
    assert_eq!(activity, [0; 4]);
}
