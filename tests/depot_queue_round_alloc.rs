pub mod common;

use std::num::NonZero;

use common::alloc::system::Tracker;
use o3::{
    alloc,
    base::num::bounded,
    depot::{
        arena::slab,
        capacity,
        queue::round::{set, values},
    },
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

type Payload = NonZero<u64>;

#[test]
fn keeps_hot_allocation() {
    let capacity = capacity::Count::new(64);
    let (slab, baseline) = Tracker::measure(|| slab::Store::<u64>::try_new(capacity));
    drop(slab.expect("slab baseline"));
    let (created, cold) = Tracker::measure(|| set::Set::<u64>::try_new(capacity));
    assert_eq!(cold, [baseline[0] + 1, baseline[1] + 64 * 8, 0, 0]);
    let mut owner = created.expect("allocate joint owner");
    Tracker::assert_idle(|| {
        for (index, entry) in owner.entries().enumerate() {
            let set::Entry::Vacant(entry) = entry else {
                panic!("fresh resident");
            };
            let ready = entry.insert(index as u64).insert();
            ready.remove().insert().requeue();
        }
        for _ in 0..256 {
            let head = owner.turn().expect("scheduled resident");
            head.advance();
        }
        while let Some(head) = owner.turn() {
            head.remove().discard();
        }
    });
    assert!(owner.is_empty());
    let freed = Tracker::begin();
    drop(owner);
    freed.assert_freed(cold[0], cold[1]);
}

#[test]
fn empty_never_allocates() {
    Tracker::assert_idle(|| {
        let mut owner = Tracker::fail_after(0, || set::Set::<u64>::try_new(capacity::Count::EMPTY))
            .expect("empty owner requests no memory");
        assert!(owner.turn().is_none());
        assert!(owner.is_empty());
    });
}

#[test]
fn exhaustion_keeps_failure() {
    for capacity in [1, 64, 256] {
        let capacity = capacity::Count::new(capacity);
        for allowed in 0..2 {
            let (created, counts) = Tracker::measure(|| {
                Tracker::fail_after(allowed, || set::Set::<u64>::try_new(capacity))
            });
            assert_eq!(created.err(), Some(alloc::Error::Exhausted));
            assert_eq!(counts[..2], counts[2..]);
        }
    }
}

#[test]
fn lanes_reject_before_init() {
    type Queue = values::Values<Payload, 1>;
    Tracker::assert_idle(|| {
        for capacity in [0, 1, 257] {
            let result = Tracker::fail_after(0, || Queue::try_new(capacity, NonZero::<usize>::MIN));
            assert_eq!(result.err(), Some(alloc::Error::Exhausted));
        }
        for (capacity, lanes) in [(usize::MAX, 1), (0, usize::MAX)] {
            let result = Queue::try_new(capacity, NonZero::new(lanes).expect("lanes"));
            assert_eq!(result.err(), Some(alloc::Error::Overflow));
        }
    });
}

#[test]
fn values_keep_layout() {
    let (created, cold) = Tracker::measure(|| values::Values::<Payload, 2, 2>::try_fixed(3));
    let queue = created.expect("value owner");
    assert_eq!((cold[0], cold[2], cold[3]), (1, 0, 0));
    Tracker::assert_idle(|| {
        let [first, second, third] =
            [0, 1, 2].map(|index| queue.try_slot(index).expect("resident"));
        first.write(Payload::MIN);
        let lanes = [0, 1].map(|lane| bounded::raw::U32::<0, 1>::new(lane).expect("lane"));
        second.lane(lanes[0]).push(Payload::MIN);
        third.lane(lanes[1]).push(Payload::MIN);
        assert_eq!(queue.lane(lanes[0]).pop_front(), Some(Payload::MIN));
        assert!(queue.lane(lanes[0]).front().is_none());
        assert_eq!(queue.lane(lanes[1]).front(), Some(Payload::MIN));
        assert!(second.get().is_none());
        assert_eq!(first.get(), Some(Payload::MIN));
    });
    let freed = Tracker::begin();
    drop(queue);
    freed.assert_freed(1, cold[1]);
}
