pub mod common;

use std::{cell::Cell, mem};

use common::{
    Counted,
    alloc::{AlignedUnit, system::Tracker},
};
use o3::depot::queue::resident::{
    Fixed, Lanes, Lease, Reject,
    handoff::{Cancel, Grant, Offer},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_affine_grants() -> Result<(), Reject<usize>> {
    let drops = [const { Cell::new(Some(0)) }; 3];
    let registry = Lanes::try_new(1, Fixed::<2>).expect("registry");
    let other = Lanes::try_new(1, Fixed::<2>).expect("other registry");
    let empty = Lanes::try_new(0, Fixed::<2>).expect("empty registry");
    let left = registry.lane::<0>();
    let right = registry.lane::<1>();
    let peer = other.lane::<0>();
    let full = empty.lane::<0>();
    let mut slot = Lease::new();
    left.try_keep(&mut slot, 7)?;
    right.try_keep(&mut slot, 9)?;
    assert!(left.is_empty());
    assert!(matches!(slot.take_grant(), Grant::Pending));
    assert_eq!(
        full.try_keep(&mut slot, 1),
        Err(Reject::Active { index: 0 })
    );
    assert_eq!(
        full.try_keep(&mut Lease::new(), 1),
        Err(Reject::Full { index: 0 })
    );
    assert!(matches!(
        right.offer_one(Counted(&drops[0])),
        Offer::Value(9)
    ));
    for lane in [peer, full] {
        assert_eq!(
            lane.try_keep(&mut slot, 11),
            Err(Reject::GrantPending { index: 0 })
        );
    }
    let Grant::Ready(grant) = slot.take_grant() else {
        panic!("grant");
    };
    assert!(matches!(slot.take_grant(), Grant::Empty));
    assert_eq!(drops[0].get(), Some(0));
    drop(grant);
    assert_eq!(drops[0].get(), Some(1));

    peer.try_keep(&mut slot, 12)?;
    assert_eq!(peer.take_one(), Some(12));
    peer.try_keep(&mut slot, 13)?;
    assert!(matches!(slot.cancel(), Cancel::Wake));
    assert!(peer.is_empty());
    assert!(matches!(slot.cancel(), Cancel::Empty));

    left.try_keep(&mut slot, 13)?;
    assert!(matches!(
        left.offer_one(Counted(&drops[1])),
        Offer::Value(13)
    ));
    let Cancel::Grant(grant) = slot.cancel() else {
        panic!("cancel");
    };
    assert!(matches!(slot.cancel(), Cancel::Empty));
    assert_eq!(drops[1].get(), Some(0));
    drop(grant);
    assert_eq!(drops[1].get(), Some(1));

    right.try_keep(&mut slot, 17)?;
    assert!(matches!(
        right.offer_one(Counted(&drops[2])),
        Offer::Value(17)
    ));
    drop(slot);
    assert_eq!(drops[2].get(), Some(1));
    let mut next = Lease::new();
    left.try_keep(&mut next, 19)?;
    assert_eq!(
        left.try_keep(&mut Lease::new(), 23),
        Err(Reject::Full { index: 0 })
    );
    Ok(())
}

#[test]
fn drain_retains_grant() -> Result<(), Reject<usize>> {
    let registry = Lanes::try_new(2, Fixed::<2>).expect("registry");
    let first = registry.lane::<0>();
    let second = registry.lane::<1>();
    Tracker::assert_idle(|| {
        let [mut sent, mut waiting] = [const { Lease::new() }; 2];
        first.try_keep(&mut sent, 10)?;
        first.try_keep(&mut waiting, 20)?;
        second.try_keep(&mut sent, 11)?;
        assert!(second.offer_one(1) == Offer::Value(11));
        assert!(second.offer_one(2) == Offer::Empty(2));

        registry.begin_drain();
        assert_eq!(
            first.try_keep(&mut sent, 30),
            Err(Reject::Draining { index: 0 })
        );
        assert!(first.offer_one(4) == Offer::Draining(4));
        assert_eq!(registry.drain_next(), Some(20));
        assert_eq!(registry.drain_next(), None);
        assert!(sent.take_grant() == Grant::Ready(1));
        first.try_keep(&mut waiting, 3)?;
        assert!(first.offer_one(5) == Offer::Value(3));
        assert!(waiting.take_grant() == Grant::Ready(5));
        Ok(())
    })
}

#[test]
fn storage_keeps_alignment() {
    let word = mem::size_of::<usize>();
    assert_eq!(
        mem::size_of::<Lanes<usize, Fixed<2>, usize, usize>>(),
        5 * word
    );
    assert_eq!(
        mem::size_of::<Option<Lease<'static, usize, Fixed<2>, usize, usize>>>(),
        3 * word
    );
    let drops = Cell::new(Some(0));
    let (result, cold) = Tracker::measure(|| Lanes::<usize, _, _, usize>::try_new(3, Fixed::<5>));
    assert_eq!(cold, [1, 512, 0, 0]);
    let registry = result.expect("aligned grant storage");
    Tracker::assert_idle(|| {
        let mut slot = Lease::new();
        let lane = registry.lane::<4>();
        lane.try_keep(&mut slot, 7).expect("aligned slot");
        assert!(matches!(
            lane.offer_one((AlignedUnit, Counted(&drops))),
            Offer::Value(7)
        ));
        assert_eq!(drops.get(), Some(0));
    });
    assert_eq!(drops.get(), Some(1));
    let ((), freed) = Tracker::measure(move || assert!(!registry.has_waiters()));
    assert_eq!(freed, [0, 0, 1, 512]);
    assert_eq!(drops.get(), Some(1));
}
