pub mod common;

use std::{mem, num::NonZero};

use common::alloc::system::Tracker;
use o3::{
    base::cell::region,
    depot::queue::resident::{self, Fixed, Lease, Reject, fifo},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_owner_and_slot() -> Result<(), Reject> {
    let owner = resident::Lanes::try_new(1, Fixed::<2>).expect("resident owner");
    let other = resident::Lanes::try_new(1, Fixed::<2>).expect("other owner");
    let [left, right] = [owner.lane::<0>(), owner.lane::<1>()];
    let [mut active, mut spare] = [const { Lease::new() }; 2];

    owner.first().try_keep(&mut active, 11)?;
    assert_eq!(
        other.lane::<1>().try_keep(&mut active, 22),
        Err(Reject::Active { index: 1 })
    );
    right.try_keep(&mut active, 33)?;
    assert_eq!(left.take_one(), None);
    assert_eq!(right.take_one(), Some(33));
    assert_eq!(
        left.try_keep(&mut spare, 44),
        Err(Reject::Full { index: 0 })
    );
    left.try_keep(&mut active, 55)?;
    drop(active);
    right.try_keep(&mut spare, 66)?;
    assert_eq!(owner.take_next(), Some(66));
    drop(spare);
    let mut next = Lease::new();
    left.try_keep(&mut next, 77)?;
    assert_eq!(owner.take_next(), Some(77));
    assert_eq!(owner.take_next(), None);
    Ok(())
}

#[test]
fn scope_retains_admission() {
    region::Seed::scope(&mut 91, |seed, source| {
        let fifo = resident::Lanes::try_new(1, fifo::Scope::new(NonZero::<usize>::MIN, seed))
            .expect("scoped owner");
        let index = fifo.try_index(0).expect("only lane");
        assert!(fifo.try_index(1).is_err());
        let mut slot = Lease::new();
        fifo.lane(index)
            .try_keep(&mut slot, *source)
            .expect("scoped value");
        assert!(fifo.first().take_one() == Some(*source));
    });
}

#[test]
fn compacts_scoped_indices() {
    let max = usize::from(u16::MAX);
    let lanes = NonZero::new(max + 2).expect("lane extent");
    region::Seed::scope(&mut (), |seed, ()| {
        let fifo = resident::Lanes::<(), _>::try_new(0, fifo::Scope::new(lanes, seed))
            .expect("scoped lane extent");
        for index in [0, max + 1] {
            let index = fifo.try_index(index).expect("admitted lane");
            assert!(fifo::Compact::try_from(index).is_err());
        }
        for position in [1, 3, max] {
            let index = fifo.try_index(position).expect("admitted lane");
            let compact = fifo::Compact::try_from(index).expect("positive compact lane");
            assert_eq!(usize::from(compact.get().get()), position);
            assert_eq!(fifo::Compact::try_from(index), Ok(compact));
            assert!(fifo.lane(index).take_one().is_none());
        }
    });
}

#[test]
fn drains_and_reuses() -> Result<(), Reject> {
    let queue =
        resident::Lanes::try_new(3, NonZero::<usize>::MIN.saturating_add(1)).expect("lanes");
    Tracker::assert_idle(|| {
        let lane0 = queue.first();
        let lane1 = queue.try_lane(1).expect("second lane");
        let [mut first, mut second, mut third] = [const { Lease::new() }; 3];
        lane0.try_keep(&mut first, 10)?;
        lane0.try_keep(&mut second, 11)?;
        lane1.try_keep(&mut third, 20)?;
        for value in [10, 20, 11] {
            assert_eq!(queue.take_next(), Some(value));
        }
        assert_eq!(queue.take_next(), None);
        lane0.try_keep(&mut first, 30)?;
        lane0.try_keep(&mut second, 31)?;
        assert_eq!(queue.take_next(), Some(30));
        assert_eq!(queue.take_next(), Some(31));
        lane0.try_keep(&mut first, 40)?;
        lane0.try_keep(&mut second, 41)?;
        lane1.try_keep(&mut third, 50)?;
        queue.begin_drain();
        assert_eq!(
            lane0.try_keep(&mut first, 99),
            Err(Reject::Draining { index: 0 })
        );
        assert_eq!(queue.take_next(), None);
        for value in [40, 41, 50] {
            assert_eq!(queue.drain_next(), Some(value));
        }
        assert_eq!(queue.drain_next(), None);
        assert!(!queue.is_draining());
        lane0.try_keep(&mut first, 60)
    })?;
    assert!(!queue.has_waiters());
    let mut next = Lease::new();
    queue
        .try_lane(0)
        .expect("first lane")
        .try_keep(&mut next, 70)?;
    assert_eq!(queue.take_next(), Some(70));
    Ok(())
}

#[test]
fn cancel_taken_lane() -> Result<(), Reject> {
    let queue = resident::Lanes::try_new(4, Fixed::<2>).expect("resident lanes");
    let [mut first, mut second, mut third, mut peer] = [const { Lease::new() }; 4];
    Tracker::assert_idle(|| {
        let lane = queue.lane::<1>();
        lane.try_keep(&mut first, 10)?;
        lane.try_keep(&mut second, 20)?;
        lane.try_keep(&mut third, 30)?;
        queue.first().try_keep(&mut peer, 90)?;
        assert_eq!(second.cancel(), None);
        lane.try_keep(&mut second, 21)?;
        assert_eq!(queue.take_next(), Some(10));
        assert_eq!(first.cancel(), Some(30));
        assert!(!first.is_active());
        assert_eq!(first.cancel(), None);
        assert_eq!(third.cancel(), Some(21));
        assert_eq!(second.cancel(), None);
        assert_eq!(queue.first().take_one(), Some(90));
        Ok(())
    })
}

#[test]
fn cancel_drain_rearm() -> Result<(), Reject> {
    region::Seed::scope(&mut (), |seed, ()| {
        let lanes = fifo::Scope::new(NonZero::<usize>::MIN.saturating_add(1), seed);
        let queue = resident::Lanes::try_new(3, lanes).expect("scoped owner");
        let lane = queue.lane(queue.try_index(1).expect("second lane"));
        let [mut first, mut second, mut peer] = [const { Lease::new() }; 3];
        queue.first().try_keep(&mut first, 10)?;
        lane.try_keep(&mut first, 11)?;
        lane.try_keep(&mut second, 20)?;
        queue.first().try_keep(&mut peer, 90)?;
        assert_eq!(lane.take_one(), Some(11));

        queue.begin_drain();
        assert_eq!(first.cancel(), None);
        assert_eq!(queue.drain_next(), Some(20));
        assert_eq!(second.cancel(), None);
        assert_eq!(queue.drain_next(), Some(90));
        assert_eq!(queue.drain_next(), None);
        assert_eq!(peer.cancel(), None);

        lane.try_keep(&mut first, 30)?;
        lane.try_keep(&mut second, 40)?;
        assert_eq!(lane.take_one(), Some(30));
        lane.try_keep(&mut first, 31)?;
        assert_eq!(first.cancel(), None);
        assert_eq!(lane.take_one(), Some(40));
        assert_eq!(second.cancel(), None);
        assert!(!queue.has_waiters());
        Ok(())
    })
}

#[test]
fn storage_is_exact() {
    let word = mem::size_of::<usize>();
    assert_eq!(
        [
            mem::size_of::<resident::Lanes<usize>>(),
            mem::size_of::<Option<resident::Lanes<usize>>>(),
            mem::size_of::<resident::Lanes<usize, Fixed<1>>>(),
            mem::size_of::<Option<resident::Lanes<usize, Fixed<1>>>>(),
        ],
        [5 * word; 4]
    );
    assert_eq!(mem::size_of::<Lease<'static, usize, Fixed<1>>>(), 2 * word);
    assert_eq!(mem::size_of::<Option<Lease<'static, usize>>>(), 3 * word);
    for (capacity, lanes, bytes) in [(0, 3, 48), (1, 3, 64), (3, 2, 80), (5, 1, 96)] {
        let lanes = NonZero::new(lanes).expect("positive extent");
        let (result, cold) =
            Tracker::measure(|| resident::Lanes::<usize>::try_new(capacity, lanes));
        assert_eq!(cold, [1, bytes, 0, 0]);
        let queue = result.expect("resident allocation");
        assert!(queue.first().take_one().is_none());
        for index in 0..lanes.get() {
            let lane = queue.try_lane(index).expect("allocated lane");
            assert_eq!(lane.take_one(), None);
        }
        for index in [lanes.get(), u32::MAX as usize, usize::MAX] {
            let error = queue.try_lane(index).err().expect("outside lane domain");
            assert_eq!(
                (error.index, error.capacity.get() as usize),
                (index, lanes.get())
            );
        }
        let ((), freed) = Tracker::measure(move || assert!(!queue.has_waiters()));
        assert_eq!(freed, [0, 0, 1, bytes]);
    }
    let (result, cold) = Tracker::measure(|| resident::Lanes::<usize, _>::try_new(5, Fixed::<1>));
    assert_eq!(cold, [1, 96, 0, 0]);
    let queue = result.expect("fixed allocation");
    let ((), freed) = Tracker::measure(move || assert!(!queue.has_waiters()));
    assert_eq!(freed, [0, 0, 1, 96]);
    let (result, activity) = Tracker::activity(|| {
        Tracker::fail_after(0, || {
            resident::Lanes::<usize>::try_new(3, NonZero::<usize>::MIN)
        })
    });
    assert!(matches!(result, Err(resident::Error::Exhausted(_))));
    activity.assert_idle();
}

#[test]
fn reuses_parked_grants() {
    use fifo::{
        Grants,
        State::{Gone, Granted, Stale, Waiting},
    };
    use o3::{
        alloc,
        base::num::{Epoch, Generation, bounded},
    };

    assert!(matches!(
        Grants::<Generation, bounded::raw::U32<0, 1>>::try_new(3),
        Err(alloc::Error::Overflow)
    ));
    let [first, middle] = [1, 2].map(Generation::from_raw);
    let shared = Generation::INITIAL;
    let grants = Grants::<Generation, u32>::try_new(3).expect("three slots");
    assert_eq!(grants.arm(3, first), Err(Stale));
    assert_eq!(grants.cancel(2, first), Gone);
    for (slot, key) in [(2, first), (0, middle), (1, shared)] {
        grants.arm(slot, key).expect("available");
    }
    assert_eq!(grants.arm(2, first), Err(Waiting));
    assert_eq!(grants.take(2, first), Waiting);
    assert_eq!(grants.cancel(0, middle), Waiting);
    assert_eq!(grants.take(0, middle), Gone);
    assert_eq!(grants.grant_one(), Some((2, first)));
    assert_eq!(grants.arm(2, first), Err(Granted));
    assert_eq!(grants.take(2, first), Gone);
    grants.arm(2, shared).expect("reused slot");
    assert_eq!(grants.cancel(2, first), Stale);
    for slot in [1, 2] {
        assert_eq!(grants.grant_one(), Some((slot, shared)));
    }
    assert_eq!(grants.grant_one(), None);
    assert_eq!(grants.cancel(2, first), Stale);
    assert_eq!(grants.take(2, shared), Granted);
    assert_eq!(grants.take(2, shared), Gone);
    assert_eq!(grants.cancel(1, shared), Granted);
    assert_eq!(grants.take(1, shared), Gone);
    assert_eq!(grants.grant_one(), None);

    let grants = Grants::<Epoch, u32>::try_new(1).expect("one slot");
    let low = Epoch::INITIAL;
    let high = low.checked_add(1 << 32).expect("high bit");
    assert_eq!(grants.arm(1, low), Err(Stale));
    assert_eq!(grants.take(1, low), Stale);
    grants.arm(0, low).expect("available");
    assert_eq!(grants.arm(0, low), Err(Waiting));
    assert_eq!(grants.arm(0, high), Err(Stale));
    for parked in [false, true] {
        if parked {
            assert_eq!(grants.grant_one(), Some((0, low)));
        }
        assert_eq!(grants.cancel(0, high), Stale);
        assert_eq!(grants.take(0, high), Stale);
    }
    assert_eq!(grants.arm(0, low), Err(Granted));
    assert_eq!(grants.take(0, low), Gone);
    grants.arm(0, high).expect("new epoch");
    assert_eq!(grants.cancel(0, high), Waiting);
    assert_eq!(grants.cancel(0, high), Gone);
}
