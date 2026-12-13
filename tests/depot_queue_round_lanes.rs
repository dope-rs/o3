pub mod common;

use std::num;

use common::alloc::system::Tracker;
use o3::base::num::bounded;
use o3::depot::{
    Bounds,
    queue::round::{self, values},
    raw::Proof,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

type Lane = bounded::raw::U32<0, 1>;
const LEFT: Lane = Lane::exact::<0>();
const RIGHT: Lane = Lane::exact::<1>();

#[test]
fn rejects_bounds() {
    let queue = values::Values::<u64, 2>::try_new(2, num::NonZero::new(2).expect("lanes"))
        .expect("queue allocation");
    Tracker::assert_idle(|| {
        let slot = queue.try_slot(1).expect("resident");
        for index in [2, usize::MAX] {
            let bounds = Bounds { index, capacity: 2 };
            assert_eq!(queue.try_slot(index).err(), Some(bounds));
            let lane = Some(round::Bounds::Lane(bounds));
            assert_eq!(slot.try_lane(index).err(), lane);
            assert_eq!(queue.try_lane(index).err(), lane);
        }
        let lane = queue.try_lane(1).expect("lane");
        slot.try_lane(1).expect("destination").push(0);
        assert!(queue.try_lane(0).expect("other lane").front().is_none());
        assert_eq!(lane.pop_front(), Some(0));
        assert!(lane.front().is_none());
    });
    let empty = values::Values::<u64, 1>::try_new(0, num::NonZero::<usize>::MIN)
        .expect("empty domain allocation");
    let bounds = Bounds {
        index: 0,
        capacity: 0,
    };
    assert_eq!(empty.try_slot(0).err(), Some(bounds));
}

#[test]
fn interleaves_lanes() {
    let queue = values::Values::<(), 1, 2>::try_fixed(2).expect("lanes");
    for (index, lane) in [LEFT, RIGHT].into_iter().enumerate() {
        queue.try_slot(index).expect("resident").lane(lane).push(());
    }
    let [lane0, lane1] = [LEFT, RIGHT].map(|lane| queue.lane(lane));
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
    let slot = values::Values::slot(unsafe { Proof::physical(&queue, slot.index()) });
    let [left, right] = [LEFT, RIGHT].map(|lane| queue.lane(lane));
    let [first, second] = [LEFT, RIGHT].map(|lane| slot.lane(lane));
    let value = num::NonZero::<u64>::MIN;

    assert!(slot.get().is_none());
    slot.write(value);
    slot.write(value.saturating_add(1));
    assert_eq!(slot.get(), Some(value.saturating_add(1)));
    assert_eq!((left.front(), right.front()), (None, None));
    for place in [&first, &first, &second] {
        values::Snapshot::insert(unsafe { Proof::initialized(place) });
    }
    let updated = Some(value.saturating_add(1));
    assert_eq!((left.front(), right.front()), (None, updated));
    assert_eq!(right.pop_front(), updated);
    assert!(slot.get().is_none());

    first.push(value);
    slot.write(value.saturating_add(2));
    assert_eq!((left.front(), right.front()), (None, None));
    assert_eq!(second.slot().take(), Some(value.saturating_add(2)));
    assert!(slot.take().is_none());
}

#[test]
fn reassigns_resident() {
    let queue = values::Values::<u64, 1, 2>::try_fixed(2).expect("value owner");
    let [first, second] = [0, 1].map(|index| queue.try_slot(index).expect("resident"));
    let [lane0, lane1] = [LEFT, RIGHT].map(|lane| queue.lane(lane));
    for peer in [None, Some(20)] {
        first.lane(LEFT).push(10);
        if let Some(value) = peer {
            second.lane(LEFT).push(value);
        }
        assert_eq!(lane0.front(), Some(10));
        assert_eq!(first.take(), Some(10));
        assert_eq!(lane0.front(), peer);
    }
    first.lane(RIGHT).push(11);
    assert_eq!(lane0.front(), Some(20));
    assert_eq!(lane0.pop_front(), Some(20));
    assert!(lane0.front().is_none());
    assert_eq!(lane1.pop_front(), Some(11));
}
