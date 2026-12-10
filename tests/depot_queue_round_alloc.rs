pub mod common;

use std::num;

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

#[test]
fn keeps_hot_allocation() {
    let capacity = capacity::Count::new(64);
    let baseline = {
        let (slab, baseline) = Tracker::measure(|| slab::Store::<u64>::try_new(capacity));
        assert!(slab.is_ok(), "required fixture outcome");
        baseline
    };
    let (created, cold) = Tracker::measure(|| set::Set::<u64>::try_new(capacity));
    assert_eq!(cold, [baseline[0] + 1, baseline[1] + 64 * 8, 0, 0]);
    let mut owner = created.expect("allocate joint owner");
    Tracker::assert_idle(|| {
        for (index, entry) in owner.entries().enumerate() {
            let entry = match entry {
                set::Entry::Vacant(entry) => Some(entry),
                _ => None,
            }
            .expect("fresh resident");
            let ready = entry.insert(index as u64).insert();
            let ready = ready.remove().insert();
            ready.requeue();
        }
        for _ in 0..256 {
            let head = owner.turn().expect("scheduled resident");
            head.advance();
        }
        while let Some(head) = owner.turn() {
            head.remove().discard();
        }
    });
    let ((), freed) = Tracker::measure(move || assert!(owner.is_empty()));
    assert_eq!(freed, [0, 0, cold[0], cold[1]]);
}

#[test]
fn empty_never_allocates() {
    let (created, cold) = Tracker::activity(|| {
        Tracker::fail_after(0, || set::Set::<u64>::try_new(capacity::Count::EMPTY))
    });
    let mut owner = created.expect("empty owner requests no memory");
    cold.assert_idle();
    assert!(owner.turn().is_none());
    Tracker::assert_idle(move || assert!(owner.is_empty()));
}

#[test]
fn exhaustion_keeps_failure() {
    for capacity in [1, 64, 256] {
        let capacity = capacity::Count::new(capacity);
        for allowed in 0..2 {
            let (created, counts) = Tracker::measure(|| {
                Tracker::fail_after(allowed, || set::Set::<u64>::try_new(capacity))
            });
            assert!(matches!(created, Err(alloc::Error::Exhausted)));
            assert_eq!(counts[0], counts[2]);
            assert_eq!(counts[1], counts[3]);
        }
    }
}

#[test]
fn lanes_reject_before_init() {
    for capacity in [0, 1, 257] {
        let (result, counts) = Tracker::activity(|| {
            Tracker::fail_after(0, || {
                values::Values::<num::NonZero<u64>, 1>::try_new(
                    capacity,
                    num::NonZero::<usize>::MIN,
                )
            })
        });
        assert!(matches!(result, Err(alloc::Error::Exhausted)));
        counts.assert_idle();
    }
    for (capacity, lanes) in [(usize::MAX, 1), (0, usize::MAX)] {
        let lanes = num::NonZero::<usize>::MIN.saturating_add(lanes - 1);
        let (result, counts) =
            Tracker::activity(|| values::Values::<num::NonZero<u64>, 1>::try_new(capacity, lanes));
        assert!(matches!(result, Err(alloc::Error::Overflow)));
        counts.assert_idle();
    }
}

#[test]
fn values_keep_layout() {
    type Payload = num::NonZero<u64>;
    let (created, cold) = Tracker::measure(|| values::Values::<Payload, 2, 2>::try_fixed(3));
    let queue = created.expect("value owner");
    assert_eq!((cold[0], cold[2], cold[3]), (1, 0, 0));
    Tracker::assert_idle(|| {
        let first = queue.try_slot(0).expect("first resident");
        let second = queue.try_slot(1).expect("second resident");
        let third = queue.try_slot(2).expect("third resident");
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
    let ((), freed) = Tracker::measure(move || drop(queue));
    assert_eq!(freed, [0, 0, 1, cold[1]]);
}
