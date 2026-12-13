pub mod common;

use common::alloc::system::Tracker;
use o3::{
    base::num::bounded,
    depot::{Bounds, queue::round::values, raw::Proof},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

type Lane = bounded::raw::U32<0, 1>;
const LANES: [Lane; 2] = [Lane::exact::<0>(), Lane::exact::<1>()];

#[test]
fn preserves_rotation() {
    let queue = values::Values::<usize, 2, 2>::try_fixed(3).expect("fixed lanes");
    let [left, right] = LANES.map(|lane| queue.lane(lane));
    let slots = [0, 1, 2].map(|index| queue.try_slot(index).expect("resident"));
    for (index, lane) in [0, 0, 1].into_iter().enumerate() {
        slots[index].lane(LANES[lane]).push(index);
    }
    let place = slots[0].lane(LANES[0]);
    place.attach();
    assert_eq!(left.front(), Some(0));
    place.push(0);
    assert_eq!(left.front(), Some(1));
    let place = slots[1].lane(LANES[1]);
    place.attach();
    assert_eq!(slots[0].take(), Some(0));
    assert!(left.front().is_none());
    assert_eq!(right.front(), Some(2));
    assert_eq!(right.pop_front(), Some(2));
    assert_eq!(right.front(), Some(1));
    let slot = place.slot();
    assert_eq!(slot.take(), Some(1));
    place.attach();
    assert!(right.pop_front().is_none());
    slot.write(3);
    place.attach();
    assert_eq!(right.pop_front(), Some(3));
    assert!(right.front().is_none());
}

#[test]
fn reinsertion_moves_behind() {
    let queue = values::Values::<usize, 2, 3>::try_fixed(4).expect("lanes must allocate");
    type Track = bounded::raw::U32<0, 2>;
    let left = Track::exact::<0>();
    let right = Track::exact::<2>();
    let lane = queue.lane(left);
    for (index, target) in [left, left, left, right].into_iter().enumerate() {
        let slot = queue.try_slot(index).expect("resident");
        slot.lane(target).push(index);
    }

    assert_eq!(lane.front(), Some(0));
    assert_eq!(lane.pop_front(), Some(0));
    queue.try_slot(0).expect("resident").lane(left).push(0);
    for expected in [1, 2, 0] {
        assert_eq!(lane.front(), Some(expected));
        assert_eq!(lane.pop_front(), Some(expected));
    }
    assert_eq!(queue.lane(right).front(), Some(3));
}

#[test]
fn retains_fixed_lanes() {
    let (queue, cold) = Tracker::count(|| values::Values::<usize, 2, 2>::try_fixed(2));
    let queue = queue.expect("fixed owner");
    assert_eq!(cold, 1);
    let [first, second] = [0, 1].map(|index| queue.try_slot(index).expect("resident"));
    let placed = first.lane(LANES[1]);
    let peer = second.lane(LANES[1]);
    let lane = queue.lane(LANES[1]);
    Tracker::assert_idle(|| {
        for _ in 0..128 {
            first.write(0);
            values::Snapshot::insert(unsafe { Proof::initialized(&placed) });
            peer.push(1);
            placed.push(0);
            assert_eq!(lane.pop_front(), Some(1));
            assert_eq!(lane.pop_front(), Some(0));
            assert!(lane.pop_front().is_none());
        }
        let upper = Bounds {
            index: 2,
            capacity: 2,
        };
        assert_eq!(queue.try_slot(2).err(), Some(upper));
    });
}

#[test]
fn retains_head() {
    let mut queue = values::Values::<usize, 1, 2>::try_fixed(4).expect("lanes");
    assert!(queue.try_head(0).expect("lane").is_none());
    for (width, next, turns) in [(2, 1, &[2, 1, 3, 0][..]), (1, 0, &[1, 0])] {
        for index in 0..2 * width {
            let slot = queue.try_slot(index).expect("resident");
            slot.lane(LANES[index / width]).push(index);
        }
        let mut head = queue.try_head(0).expect("lane").expect("front");
        assert_eq!(head.get(), 0);
        head.rotate();
        assert_eq!(head.get(), next);
        assert_eq!(queue.active::<0>().expect("first turn").get(), turns[0]);
        for &expected in turns {
            assert_eq!(queue.active::<0>().expect("active turn").pop(), expected);
        }
        assert!(queue.active::<0>().is_none());
    }
}
