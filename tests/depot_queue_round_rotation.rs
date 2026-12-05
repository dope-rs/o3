pub mod common;

use std::num;

use common::alloc::system::Tracker;
use o3::depot::{
    queue::round::{phase, values},
    raw::{Admit as _, Proof},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn preserves_rotation() {
    let queue =
        values::Values::<usize, 2>::try_new(3, num::NonZero::<usize>::MIN.saturating_add(1))
            .expect("required fixture outcome");
    for (index, lane) in [(0, 0), (1, 0), (2, 1)] {
        queue
            .try_slot(index)
            .expect("resident")
            .try_lane(lane)
            .expect("destination")
            .push(index);
    }
    let place = queue
        .try_slot(0)
        .expect("resident")
        .try_lane(0)
        .expect("destination");
    // SAFETY: this same slot is initialized and no effect intervenes.
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    assert_eq!(
        queue
            .try_lane(0)
            .expect("lane")
            .front()
            .map(|(_, value)| value),
        Some(0)
    );
    place.push(0);
    assert_eq!(
        queue
            .try_lane(0)
            .expect("lane")
            .front()
            .map(|(_, value)| value),
        Some(1)
    );
    let place = queue
        .try_slot(1)
        .expect("resident")
        .try_lane(1)
        .expect("destination");
    // SAFETY: membership changes preserve this same initialized slot.
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    queue.try_slot(0).expect("resident").take();
    assert!(queue.group::<0>().active().is_none());
    let lane = queue.try_lane(1).expect("lane");
    assert_eq!(lane.front().map(|(_, value)| value), Some(2));
    let stale = lane.front();
    assert!(stale.is_some());
    // SAFETY: no effect intervenes before this admitted head rotates.
    let mut front = unsafe { Proof::<_, phase::Ready>::new(lane) }
        .admit()
        .expect("rotation retains the next front");
    front.rotate();
    // SAFETY: the rotation ended; this readmission does not mutate membership.
    assert!(
        stale
            .and_then(|(snapshot, _)| {
                unsafe { Proof::<_, phase::Ready>::new(snapshot) }.admit()
            })
            .is_none()
    );
    assert_eq!(front.index(), 1);
    assert_eq!(front.pop(), 1);
    assert_eq!(
        queue
            .try_lane(1)
            .expect("lane")
            .front()
            .map(|(_, value)| value),
        Some(2)
    );
    queue.try_slot(2).expect("resident").take();
    // SAFETY: this empty topology is unchanged during admission.
    assert!(
        unsafe { Proof::<_, phase::Ready>::new(queue.try_lane(1).expect("lane")) }
            .admit()
            .is_none()
    );
    assert!(queue.group::<1>().active().is_none());
}

#[test]
fn proofs_reject_stale() {
    let queue =
        values::Values::<usize, 2>::try_new(4, num::NonZero::<usize>::MIN.saturating_add(2))
            .expect("the stale-proof lanes must allocate");
    let lane0 = queue.try_lane(0).expect("lane");
    let group0 = queue.group::<0>();
    for (index, lane) in [(0, 0), (1, 0), (2, 0), (3, 2)] {
        queue
            .try_slot(index)
            .expect("resident")
            .try_lane(lane)
            .expect("destination")
            .push(index);
    }

    let (front, _) = lane0
        .front()
        .expect("lane front must exist before invalidation");
    assert_eq!(lane0.pop_front(), Some(0));
    queue
        .try_slot(0)
        .expect("resident")
        .try_lane(0)
        .expect("destination")
        .push(0);
    // SAFETY: the effect ended before this old front is readmitted.
    assert!(
        unsafe { Proof::<_, phase::Ready>::new(front) }
            .admit()
            .is_none()
    );

    let (turn, value) = group0
        .active()
        .expect("group turn must exist before invalidation");
    assert_eq!(value, 1);
    assert_eq!(group0.next(), Some(1));
    // SAFETY: fair consumption ended before this old turn is readmitted.
    assert!(
        unsafe { Proof::<_, phase::Ready>::new(turn) }
            .admit()
            .is_none()
    );
    assert_eq!(group0.active().map(|(_, value)| value), Some(3));
}

#[test]
fn retains_fixed_lanes() {
    use o3::base::num::bounded;

    let (queue, cold) = Tracker::measure(|| values::Values::<usize, 2, 2>::try_fixed(2));
    let queue = queue.expect("fixed owner");
    assert_eq!(cold[0], 1);
    let first = queue.try_slot(0).expect("first resident");
    let second = queue.try_slot(1).expect("second resident");
    let placed = first.lane(bounded::raw::U32::<0, 1>::exact::<1>());
    let peer = second.lane(bounded::raw::U32::<0, 1>::exact::<1>());
    let lane = queue.lane(bounded::raw::U32::<0, 1>::exact::<1>());
    let ((), hot) = Tracker::measure(|| {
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
    assert_eq!(hot, [0; 4]);
}

#[test]
fn retains_head() {
    let queue =
        values::Values::<usize, 1>::try_new(3, num::NonZero::<usize>::MIN.saturating_add(1))
            .expect("lanes");
    // SAFETY: this test owns the empty topology through this admission.
    let empty = unsafe { Proof::<_, phase::Ready>::new(queue.try_lane(0).expect("lane")) };
    assert!(empty.admit().is_none());
    for (index, lane) in [(0, 0), (1, 0), (2, 1)] {
        queue
            .try_slot(index)
            .expect("resident")
            .try_lane(lane)
            .expect("destination")
            .push(index);
    }
    let group = queue.group::<0>();
    // SAFETY: no alias mutates membership until this admitted head is consumed.
    let mut head = unsafe { Proof::<_, phase::Ready>::new(queue.try_lane(0).expect("lane")) }
        .admit()
        .expect("queued head");
    assert_eq!((head.index(), head.get()), (0, 0));
    head.rotate();
    assert_eq!((head.index(), head.get()), (1, 1));
    assert_eq!(group.active().map(|(_, value)| value), Some(2));
    assert_eq!(head.pop(), 1);
    // SAFETY: lane 1 retains its sole resident throughout rotation.
    let mut single = unsafe { Proof::<_, phase::Ready>::new(queue.try_lane(1).expect("lane")) }
        .admit()
        .expect("single resident in the leading lane");
    single.rotate();
    assert_eq!(single.index(), 2);
    assert_eq!(group.active().map(|(_, value)| value), Some(0));
    assert_eq!(single.pop(), 2);
    // SAFETY: no alias mutates membership until this admitted head is consumed.
    let mut head = unsafe { Proof::<_, phase::Ready>::new(queue.try_lane(0).expect("lane")) }
        .admit()
        .expect("single head");
    head.rotate();
    assert_eq!(head.index(), 0);
    assert_eq!(head.pop(), 0);
    assert!(group.active().is_none());
}
