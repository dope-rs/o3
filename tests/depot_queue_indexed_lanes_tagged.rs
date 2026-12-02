pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, num::NonZero};

use common::{
    alloc::system::Tracker,
    depot::queue::indexed::slab::{Value, layout::Aligned},
};
use o3::{
    alloc,
    depot::{
        self, capacity,
        queue::{indexed::lanes::runtime, links, tagged},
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

#[test]
fn retains_lane_payloads() {
    let dropped = Cell::new(Some(0));
    {
        let queue = runtime::Fifo::<Value<'_>, _, _, links::raw::List>::try_from(
            capacity::Count::new(3),
            capacity::Count::new(2),
        )
        .expect("lanes");
        let source = NonZero::<u32>::MAX;
        let target = NonZero::new(u32::MAX - 1).expect("target");
        let indices = [0, 1, 2].map(|index| links::Index::try_new(index).expect("index"));
        for (position, index) in indices.into_iter().enumerate() {
            let node = &queue.nodes()[position];
            // SAFETY: each unpublished payload is initialized before its exact hook is linked.
            unsafe {
                (*node.value.get()).write(Value {
                    id: 1 << position,
                    dropped: &dropped,
                });
                node.hook.push::<true, _>(&queue, source, index);
            }
        }
        let middle = &queue.nodes()[1].hook;
        // SAFETY: the middle node is retained in source, then exclusively detached before target.
        unsafe {
            middle.unlink(&queue, indices[1]);
            middle.push::<true, _>(&queue, target, indices[1]);
        }
        let heads = depot::raw::TagStore::heads(&queue);
        assert_eq!(heads[0].front(), Some(2));
        assert_eq!(heads[1].front(), Some(1));
        // SAFETY: this is the represented source head in this exclusively owned queue.
        let front = unsafe { tagged::raw::Head::pop_front(&heads[0], &queue, source) }
            .expect("front");
        assert_eq!(front, indices[2]);
        // SAFETY: removal transferred the sole initialized payload duty to this caller.
        drop(unsafe { (*queue.nodes()[front.get()].value.get()).assume_init_read() });
        assert_eq!(dropped.get(), Some(4));
    }
    assert_eq!(dropped.get(), Some(7));
}
