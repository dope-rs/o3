pub mod common;

use common::alloc::system::Tracker;
use o3::{
    base::num::bounded,
    depot::{queue::round::values, raw::Proof},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

fn lane<const MAX: u32>(index: u32) -> bounded::raw::U32<0, MAX> {
    bounded::raw::U32::new(index).expect("lane")
}

#[test]
fn preserves_rotation() {
    let queue = values::Values::<usize, 2, 2>::try_fixed(3).expect("required fixture outcome");
    let lanes = [0, 1].map(lane::<1>);
    for (index, lane) in [(0, 0), (1, 0), (2, 1)] {
        queue
            .try_slot(index)
            .expect("resident")
            .lane(lanes[lane])
            .push(index);
    }
    let place = queue.try_slot(0).expect("resident").lane(lanes[0]);
    // SAFETY: this same slot is initialized and no effect intervenes.
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    assert_eq!(queue.lane(lanes[0]).front(), Some(0));
    place.push(0);
    assert_eq!(queue.lane(lanes[0]).front(), Some(1));
    let place = queue.try_slot(1).expect("resident").lane(lanes[1]);
    // SAFETY: membership changes preserve this same initialized slot.
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    queue.try_slot(0).expect("resident").take();
    assert!(queue.lane(lanes[0]).front().is_none());
    let lane = queue.lane(lanes[1]);
    assert_eq!(lane.front(), Some(2));
    assert_eq!(lane.pop_front(), Some(2));
    assert_eq!(queue.lane(lanes[1]).front(), Some(1));
    queue.try_slot(1).expect("resident").take();
    assert!(queue.lane(lanes[1]).pop_front().is_none());
    assert!(queue.lane(lanes[1]).front().is_none());
}

#[test]
fn reinsertion_moves_behind() {
    let queue = values::Values::<usize, 2, 3>::try_fixed(4).expect("lanes must allocate");
    let lanes = [0, 1, 2].map(lane::<2>);
    let lane0 = queue.lane(lanes[0]);
    for (index, lane) in [(0, 0), (1, 0), (2, 0), (3, 2)] {
        queue
            .try_slot(index)
            .expect("resident")
            .lane(lanes[lane])
            .push(index);
    }

    assert_eq!(lane0.front(), Some(0));
    assert_eq!(lane0.pop_front(), Some(0));
    queue.try_slot(0).expect("resident").lane(lanes[0]).push(0);
    assert_eq!(lane0.front(), Some(1));
    assert_eq!(lane0.pop_front(), Some(1));
    assert_eq!(lane0.front(), Some(2));
    assert_eq!(lane0.pop_front(), Some(2));
    assert_eq!(lane0.pop_front(), Some(0));
    assert_eq!(queue.lane(lanes[2]).front(), Some(3));
}

#[test]
fn retains_fixed_lanes() {
    let (queue, cold) = Tracker::measure(|| values::Values::<usize, 2, 2>::try_fixed(2));
    let queue = queue.expect("fixed owner");
    assert_eq!(cold[0], 1);
    let first = queue.try_slot(0).expect("first resident");
    let second = queue.try_slot(1).expect("second resident");
    let placed = first.lane(bounded::raw::U32::<0, 1>::exact::<1>());
    let peer = second.lane(bounded::raw::U32::<0, 1>::exact::<1>());
    let lane = queue.lane(bounded::raw::U32::<0, 1>::exact::<1>());
    Tracker::assert_idle(|| {
        for _ in 0..128 {
            first.write(0);
            // SAFETY: this exact slot is initialized immediately before insertion.
            values::Snapshot::insert(unsafe { Proof::new(&placed) });
            peer.push(1);
            placed.push(0);
            assert_eq!(lane.pop_front(), Some(1));
            assert_eq!(lane.pop_front(), Some(0));
            assert!(lane.pop_front().is_none());
        }
        assert_eq!(
            queue.try_slot(2).err().expect("range"),
            o3::depot::queue::indexed::shared::Bounds {
                index: 2,
                capacity: 2
            }
        );
    });
}

#[test]
fn retains_head() {
    let mut queue = values::Values::<usize, 1, 2>::try_fixed(4).expect("lanes");
    let lanes = [0, 1].map(lane::<1>);
    assert!(queue.try_head(0).expect("lane").is_none());
    for (index, lane) in [(0, 0), (1, 0), (2, 1), (3, 1)] {
        queue
            .try_slot(index)
            .expect("resident")
            .lane(lanes[lane])
            .push(index);
    }
    let mut head = queue.try_head(0).expect("lane").expect("front");
    assert_eq!(head.get(), 0);
    head.rotate();
    assert_eq!(head.get(), 1);
    assert_eq!(queue.active::<0>().expect("first turn").get(), 2);
    for expected in [2, 1, 3, 0] {
        assert_eq!(queue.active::<0>().expect("active turn").pop(), expected);
    }
    assert!(queue.active::<0>().is_none());
}
