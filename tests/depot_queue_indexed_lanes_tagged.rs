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
        self,
        capacity::{self, Count},
        queue::{
            indexed::{lanes::runtime, planes::groups},
            links, tagged,
        },
    },
};

type Shape<H> = tagged::Domain<[H], Count, Count>;

#[test]
fn rejects_shape() {
    let shape = Shape::<links::raw::Chain>::try_from(Count::MAX, Count::new(3));
    assert_eq!(
        shape.err().map(tagged::Error::from),
        Some(tagged::Error::Shape(tagged::shape::Error::Overlap {
            capacity: capacity::Count::MAX,
            lanes: capacity::Count::new(3),
        }))
    );
}

#[test]
fn failure_is_inert() {
    let shape = Shape::try_from(Count::new(3), Count::new(2)).expect("lanes");
    let failed = Tracker::assert_idle(|| {
        Tracker::fail_after(0, || runtime::Fifo::<Aligned<'_>>::try_new(shape))
    });
    assert_eq!(
        failed.err().map(tagged::Error::<Count, Count>::from),
        Some(tagged::Error::Allocation(alloc::Error::Exhausted))
    );
}

#[test]
fn bound_lanes() {
    let slots = capacity::Limit::<3>::fixed::<3>();
    let shape = tagged::Domain::bounded(
        groups::Rows::<_, 2>::new(slots),
        groups::Buckets::<_, 4>::new(slots),
    );
    let (queue, calls) =
        Tracker::count(|| runtime::Fifo::<(), _, _, links::raw::List>::try_new(shape));
    let queue = queue.expect("lanes");
    assert_eq!(calls, 1);
    assert_eq!(queue.nodes().len(), 6);
    for (node, index) in queue.nodes().iter().zip(links::Index::positions(0..6)) {
        assert!(!node.hook.is_linked(index));
    }
    let heads = depot::raw::TagStore::heads(&queue);
    assert_eq!(heads.len(), 16);
    assert!(heads.iter().all(links::raw::List::is_empty));
    assert_eq!(queue.endpoint(1 << 63).get(), u32::MAX);
    assert_eq!(queue.endpoint(u64::MAX).get(), u32::MAX - 15);
}

#[test]
fn retains_lane_payloads() {
    use o3::depot::queue::tagged::raw::Head as _;

    let dropped = &Cell::new(Some(0));
    let shape = Shape::try_from(Count::new(3), Count::new(2)).expect("lanes");
    let queue = runtime::Fifo::<Value<'_>, _, _, links::raw::List>::try_new(shape).expect("fifo");
    let source = NonZero::<u32>::MAX;
    let target = NonZero::new(u32::MAX - 1).expect("target");
    let [first, middle, last] = [0, 1, 2].map(|i| links::Index::try_new(i).expect("node"));
    for (index, id) in [(first, 1), (middle, 2), (last, 4)] {
        let node = &queue.nodes()[index.get()];
        unsafe {
            (*node.value.get()).write(Value { id, dropped });
            node.hook.push::<true, _>(&queue, source, index);
        }
    }
    let hook = &queue.nodes()[middle.get()].hook;
    unsafe {
        hook.unlink(&queue, middle);
        hook.push::<true, _>(&queue, target, middle);
    }
    let heads = depot::raw::TagStore::heads(&queue);
    assert_eq!(heads[0].first(), Some(last));
    assert_eq!(heads[1].first(), Some(middle));
    let node = &queue.nodes()[last.get()];
    unsafe { node.hook.unlink_front(&queue, source, last) };
    assert!(!node.hook.is_linked(last));
    let value = unsafe { (*node.value.get()).assume_init_read() };
    assert_eq!((value.id, dropped.get()), (4, Some(0)));
    drop(value);
    assert_eq!(dropped.get(), Some(4));
    unsafe { hook.unlink(&queue, middle) };
    assert!(heads[1].is_empty());
    assert_eq!(heads[0].first(), Some(first));
    unsafe { hook.push::<true, _>(&queue, target, middle) };
    drop(queue);
    assert_eq!(dropped.get(), Some(7));
}

#[test]
fn fixed_hooks() {
    let shape = tagged::Domain::<[links::raw::Chain; 2]>::try_from(capacity::Count::new(3))
        .expect("disjoint lanes");
    let mut block = shape.allocate::<()>().expect("fixed block");
    let endpoint = NonZero::new(u32::MAX - 1).expect("second lane");
    let [first, middle, last] = [0, 1, 2].map(|i| links::Index::try_new(i).expect("node"));
    for index in [first, middle, last] {
        block[index.get()].value.get_mut().write(());
        unsafe {
            block[index.get()]
                .hook
                .push::<false, _>(&block, endpoint, index)
        };
    }

    let [idle, lane] = block.state();
    unsafe { block[1].hook.unlink(&block, middle) };
    assert_eq!(lane.first(), Some(first));
    let front = &block[0].hook;
    assert_eq!(unsafe { front.next_in(endpoint) }, Some(last));
    unsafe { front.unlink_front(&block, endpoint, first) };
    assert_eq!((lane.first(), lane.last()), (Some(last), Some(last)));
    unsafe { block[2].hook.unlink(&block, last) };
    assert!(idle.is_empty() && lane.is_empty());
}

#[test]
fn retains_fixed_credit() {
    use common::depot::queue::indexed::slab::{READY, WAITING};
    use o3::depot::queue::{indexed::lanes::Fixed, tagged::entry::Error};

    let dropped = &Cell::new(Some(0));
    let capacity = capacity::Limit::<4>::fixed::<4>();
    let (queue, calls) = Tracker::count(|| Fixed::<Value<'_>, _, 2>::try_new(capacity));
    let mut queue = queue.expect("fixed lanes");
    assert_eq!(calls, 1);
    let [first, middle, last, send, outside] =
        [0, 1, 2, 3, 4].map(|i| links::Index::try_new(i).expect("slot"));
    assert_eq!(
        queue.try_vacant(outside, READY).err(),
        Some(Error::Index(depot::Bounds {
            index: outside,
            capacity,
        }))
    );
    assert!(queue.linked(outside).is_none());
    assert!(queue.try_vacant(first, WAITING).is_ok());
    assert!(queue.is_empty(WAITING));
    for (index, lane, id) in [
        (first, READY, 1),
        (middle, READY, 2),
        (last, READY, 4),
        (send, WAITING, 8),
    ] {
        queue
            .try_vacant(index, lane)
            .expect("idle")
            .push_back(Value { id, dropped });
    }
    assert_eq!(
        queue.try_vacant(middle, WAITING).err(),
        Some(Error::Linked {
            index: middle,
            previous: first.raw(),
            next: last.raw(),
        })
    );
    assert!(queue.front(READY).is_ok());
    let cancel = queue.linked(middle).expect("registered");
    assert_eq!(cancel.get().id, 2);
    drop(cancel.into_payload());
    assert_eq!(dropped.get(), Some(2));
    assert!(queue.linked(middle).is_none());
    queue
        .try_vacant(middle, WAITING)
        .expect("reuse")
        .push_back(Value { id: 16, dropped });
    assert_eq!(queue.linked(middle).expect("reused").get().id, 16);
    for expected in [1, 4, 8] {
        let Ok(head) = queue.front(READY).or_else(|owner| owner.front(WAITING)) else {
            panic!("pending credit");
        };
        assert_eq!(head.into_payload().into_inner().id, expected);
    }
    assert!(queue.is_empty(READY));
    assert!(!queue.is_empty(WAITING));
    assert_eq!(dropped.get(), Some(15));
    drop(queue);
    assert_eq!(dropped.get(), Some(31));
}
