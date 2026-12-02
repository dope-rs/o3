pub mod common;

use std::num;

use common::alloc::system::Tracker;
use o3::base::num::bounded;
use o3::depot::{
    queue::round::{self, phase, values},
    raw::{Admit as _, Proof},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn rejects_bounds() {
    let queue = values::Values::<u64, 2>::try_new(2, num::NonZero::<usize>::MIN.saturating_add(1))
        .expect("queue allocation");
    let ((), counts) = Tracker::measure(|| {
        for index in [2, usize::MAX] {
            let error = queue.try_slot(index).err().expect("resident bounds");
            assert_eq!(
                error,
                o3::depot::queue::indexed::shared::Bounds { index, capacity: 2 }
            );
        }
        for index in [2, usize::MAX] {
            let error = queue.try_lane(index).err().expect("lane bounds");
            assert_eq!(error, round::Bounds::Lane { index, capacity: 2 });
            let slot = queue.try_slot(0).expect("resident");
            let error = slot.try_lane(index).err().expect("destination bounds");
            assert_eq!(error, round::Bounds::Lane { index, capacity: 2 });
        }
        assert!(queue.group::<0>().active().is_none());
        assert!(queue.group::<1>().active().is_none());
        queue
            .try_slot(1)
            .expect("resident")
            .try_lane(1)
            .expect("lane")
            .push(0);
        assert_eq!(queue.group::<1>().next(), Some(0));
        assert!(queue.group::<1>().active().is_none());
    });
    assert_eq!(counts, [0; 4]);
    let empty = values::Values::<u64, 1>::try_new(0, num::NonZero::<usize>::MIN)
        .expect("empty domain allocation");
    let error = empty
        .try_slot(0)
        .err()
        .expect("empty domain has no resident");
    assert_eq!(
        error,
        o3::depot::queue::indexed::shared::Bounds {
            index: 0,
            capacity: 0
        }
    );
}

#[test]
fn callbacks_recheck_order() {
    let queue = values::Values::<(), 1>::try_new(2, num::NonZero::<usize>::MIN.saturating_add(1))
        .expect("lanes");
    for index in 0..2 {
        queue
            .try_slot(index)
            .expect("resident")
            .try_lane(index)
            .expect("lane")
            .push(());
    }
    let lane0 = queue.try_lane(0).expect("lane");
    let lane1 = queue.try_lane(1).expect("lane");
    let (turn, _) = queue.group::<0>().active().expect("turn");
    let (rotate, _) = lane0.front().expect("front");
    // SAFETY: no effect intervenes between admission and rotation.
    unsafe { Proof::<_, phase::Ready>::new(rotate) }
        .admit()
        .expect("front")
        .rotate();
    // SAFETY: the preceding effect has ended; this observation may be stale.
    assert!(
        unsafe { Proof::<_, phase::Ready>::new(turn) }
            .admit()
            .is_none()
    );
    let (front, _) = lane0.front().expect("front");
    assert!(lane1.pop_front().is_some());
    // SAFETY: the other lane's effect has ended before this admission.
    assert!(
        unsafe { Proof::<_, phase::Ready>::new(front) }
            .admit()
            .is_some()
    );
}

#[test]
fn values_retain_detached() {
    let queue = values::Values::<num::NonZero<u64>, 2, 2>::try_fixed(1).expect("value owner");
    let slot = queue.try_slot(0).expect("resident");
    // SAFETY: this index was admitted by this exact unchanged queue.
    let slot = values::Values::slot(unsafe { Proof::new((&queue, slot.index())) });
    let first = slot.try_lane(0).expect("first lane");
    let second = slot.try_lane(1).expect("second lane");
    let value = num::NonZero::<u64>::MIN;

    assert!(slot.get().is_none());
    slot.write(value);
    slot.write(value.saturating_add(1));
    assert_eq!(slot.get(), Some(value.saturating_add(1)));
    assert!(!queue.has_pending());
    let lane = bounded::raw::U32::<0, 1>::exact::<0>();
    let place = slot.lane(lane);
    // SAFETY: the slot remains initialized; insertion changes links only.
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    values::Snapshot::insert(unsafe { Proof::new(&place) });
    values::Snapshot::insert(unsafe { Proof::new(&second) });
    assert!(queue.group::<0>().active().is_none());
    assert!(queue.has_pending());
    assert_eq!(queue.group::<1>().next(), Some(value.saturating_add(1)));
    assert!(slot.get().is_none());

    first.push(value);
    slot.write(value.saturating_add(2));
    assert!(!queue.has_pending());
    assert_eq!(second.slot().take(), Some(value.saturating_add(2)));
    assert!(slot.take().is_none());
}

#[test]
fn values_recheck_callbacks() {
    let queue = values::Values::<u64, 1, 2>::try_fixed(2).expect("value owner");
    let first = queue.try_slot(0).expect("first resident");
    let second = queue.try_slot(1).expect("second resident");
    let lane0 = queue.try_lane(0).expect("first lane");
    let lane1 = queue.try_lane(1).expect("second lane");
    first.try_lane(0).expect("first destination").push(10);
    let (stale, value) = lane0.front().expect("initial front");
    assert_eq!(value, 10);
    assert_eq!(first.take(), Some(10));
    // SAFETY: the effect ended before this stale observation is readmitted.
    assert!(
        unsafe { Proof::<_, phase::Ready>::new(stale) }
            .admit()
            .is_none()
    );
    first.try_lane(0).expect("first destination").push(10);
    second.try_lane(0).expect("second destination").push(20);

    let (front, value) = lane0.front().expect("first front");
    assert_eq!(first.take(), Some(10));
    first.try_lane(1).expect("new destination").push(11);
    assert_eq!(value, 10);
    // SAFETY: the move to the other lane ended before this admission.
    assert!(
        unsafe { Proof::<_, phase::Ready>::new(front) }
            .admit()
            .is_none()
    );
    let (front, _) = lane0.front().expect("remaining front");
    // SAFETY: no effect intervenes before the admitted head is consumed.
    let head = unsafe { Proof::<_, phase::Ready>::new(front) }
        .admit()
        .expect("remaining head");
    assert_eq!(head.pop(), 20);
    assert_eq!(lane1.pop_front(), Some(11));
}
