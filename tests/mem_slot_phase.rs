pub mod common;

use common::{Order, depot::arena::slab::external::Pinned};
use o3::depot::array::{Phase, Phases, Selection, Vacancy};
use std::{cell::Cell, convert, marker::PhantomPinned, pin::pin, ptr};

#[test]
fn phases_keep_ownership() {
    let drops = Cell::new(0);
    let mut direct = pin!(Phase::new(Pinned::new(&drops)));
    let Selection::Live(mut live) = direct.as_mut().select() else {
        unreachable!("live")
    };
    let job = live.pin();
    job.address.set(ptr::from_ref(job.as_ref().get_ref()));
    live.complete(PhantomPinned);
    assert_eq!(drops.get(), 1);
    let Selection::Staged(done) = direct.as_mut().select() else {
        unreachable!("staged")
    };
    let _: PhantomPinned = done.take();
    assert!(matches!(direct.as_mut().select(), Selection::Vacant));

    let order = Cell::new(Some(0));
    let mut jobs = pin!(Phases::<_, _, _, 2>::from_fn(|_| Pinned::new(&drops)));
    assert!(jobs.as_mut().fresh().is_some());
    for index in 0..2 {
        let mut fresh = jobs.as_mut().fresh().expect("fresh");
        assert_eq!(fresh.position().index(), index);
        let job = fresh.pin();
        job.address.set(ptr::from_ref(job.as_ref().get_ref()));
        if index == 0 {
            fresh.pending(Order(&order, 4));
        } else {
            fresh.complete(Order(&order, 2));
        }
    }
    assert!(jobs.as_mut().fresh().is_none());
    assert!(jobs.as_mut().registered(Vacancy::at::<1>()).is_none());
    assert!(jobs.as_mut().completed().is_none());
    let mut bound = jobs.as_mut().registered(Vacancy::at::<0>()).expect("key");
    assert_eq!(bound.key().1, 4);
    let job = bound.pin();
    assert!(ptr::eq(job.address.get(), job.as_ref().get_ref()));
    let (key, detached) = bound.detach();
    detached.complete(Order(&order, 1));
    assert_eq!(drops.get(), 3);
    let results = jobs.as_mut().completed().expect("all staged").take();
    assert_eq!(order.get(), Some(0));
    for item in results {
        drop(item);
    }
    drop(key);
    assert_eq!(order.get(), Some(124));
    assert_eq!(jobs.as_mut().completed().expect("empty").take().count(), 0);

    order.set(Some(0));
    {
        let mut rows = Phases::<_, _, _, 4>::default();
        for digit in 1..=3 {
            rows.try_push(Order(&order, digit)).expect("space");
        }
        let mut rows = pin!(rows);
        rows.as_mut()
            .fresh()
            .expect("first")
            .pending(Order(&order, 4));
        rows.as_mut()
            .fresh()
            .expect("second")
            .complete(Order(&order, 5));
        for (key, live) in rows.as_mut().drain() {
            live.discard();
            drop(key);
        }
        assert!(rows.as_mut().completed().is_none());
        assert_eq!(order.get(), Some(214));
    }
    assert_eq!(order.get(), Some(21453));

    {
        let mut rows = pin!(Phases::<_, (), _, 1>::from_map([()], convert::identity));
        rows.as_mut()
            .fresh()
            .expect("only")
            .pending(Order(&order, 6));
    }
    assert_eq!(order.get(), Some(214536));
}
