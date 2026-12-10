pub mod common;

use std::num;

use common::alloc::system::Tracker;
use o3::base::num::bounded;
use o3::depot::{
    queue::{
        indexed::shared,
        round::{Bounds, values},
    },
    raw::Proof,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

fn lane(index: u32) -> bounded::raw::U32<0, 1> {
    bounded::raw::U32::new(index).expect("lane")
}

#[test]
fn rejects_bounds() {
    let queue = values::Values::<u64, 2>::try_new(2, num::NonZero::new(2).expect("lanes"))
        .expect("queue allocation");
    Tracker::assert_idle(|| {
        let slot = queue.try_slot(1).expect("resident");
        for index in [2, usize::MAX] {
            let error = queue.try_slot(index).err().expect("resident bounds");
            assert_eq!(error, shared::Bounds { index, capacity: 2 });
            let error = Bounds::Lane { index, capacity: 2 };
            assert_eq!(slot.try_lane(index).err(), Some(error));
            assert_eq!(queue.try_lane(index).err(), Some(error));
        }
        let lane = queue.try_lane(1).expect("lane");
        slot.try_lane(1).expect("destination").push(0);
        assert!(queue.try_lane(0).expect("other lane").front().is_none());
        assert_eq!(lane.pop_front(), Some(0));
        assert!(lane.front().is_none());
    });
    let empty = values::Values::<u64, 1>::try_new(0, num::NonZero::<usize>::MIN)
        .expect("empty domain allocation");
    let error = empty
        .try_slot(0)
        .err()
        .expect("empty domain has no resident");
    assert_eq!(
        error,
        shared::Bounds {
            index: 0,
            capacity: 0
        }
    );
}

#[test]
fn interleaves_lanes() {
    let queue = values::Values::<(), 1, 2>::try_fixed(2).expect("lanes");
    let lanes = [0, 1].map(lane);
    for (index, lane) in lanes.into_iter().enumerate() {
        queue.try_slot(index).expect("resident").lane(lane).push(());
    }
    let lane0 = queue.lane(lanes[0]);
    let lane1 = queue.lane(lanes[1]);
    assert!(lane1.front().is_some());
    assert!(lane0.front().is_some());
    assert!(lane1.pop_front().is_some());
    assert!(lane0.front().is_some());
    assert!(lane1.front().is_none());
}

#[test]
fn values_retain_detached() {
    let queue = values::Values::<num::NonZero<u64>, 2, 2>::try_fixed(1).expect("value owner");
    let slot = queue.try_slot(0).expect("resident");
    // SAFETY: this index was admitted by this exact unchanged queue.
    let slot = values::Values::slot(unsafe { Proof::new((&queue, slot.index())) });
    let lanes = [0, 1].map(lane);
    let pending = || lanes.iter().any(|lane| queue.lane(*lane).front().is_some());
    let first = slot.lane(lanes[0]);
    let second = slot.lane(lanes[1]);
    let value = num::NonZero::<u64>::MIN;

    assert!(slot.get().is_none());
    slot.write(value);
    slot.write(value.saturating_add(1));
    assert_eq!(slot.get(), Some(value.saturating_add(1)));
    assert!(!pending());
    let lane = bounded::raw::U32::<0, 1>::exact::<0>();
    let place = slot.lane(lane);
    // SAFETY: the slot remains initialized; insertion changes links only.
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    values::Snapshot::insert(unsafe { Proof::new(&second) });
    assert!(queue.lane(lanes[0]).front().is_none());
    assert!(pending());
    assert_eq!(
        queue.lane(lanes[1]).pop_front(),
        Some(value.saturating_add(1))
    );
    assert!(slot.get().is_none());

    first.push(value);
    slot.write(value.saturating_add(2));
    assert!(!pending());
    assert_eq!(second.slot().take(), Some(value.saturating_add(2)));
    assert!(slot.take().is_none());
}

#[test]
fn reassigns_resident() {
    let queue = values::Values::<u64, 1, 2>::try_fixed(2).expect("value owner");
    let first = queue.try_slot(0).expect("first resident");
    let second = queue.try_slot(1).expect("second resident");
    let lanes = [0, 1].map(lane);
    let lane0 = queue.lane(lanes[0]);
    let lane1 = queue.lane(lanes[1]);
    first.lane(lanes[0]).push(10);
    assert_eq!(lane0.front(), Some(10));
    assert_eq!(first.take(), Some(10));
    assert!(lane0.front().is_none());
    first.lane(lanes[0]).push(10);
    second.lane(lanes[0]).push(20);

    assert_eq!(lane0.front(), Some(10));
    assert_eq!(first.take(), Some(10));
    first.lane(lanes[1]).push(11);
    assert_eq!(lane0.front(), Some(20));
    assert_eq!(lane0.pop_front(), Some(20));
    assert!(lane0.front().is_none());
    assert_eq!(lane1.pop_front(), Some(11));
}
