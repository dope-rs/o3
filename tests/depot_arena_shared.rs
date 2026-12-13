pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, ptr, rc::Rc};

use common::{Counted, alloc::system::Tracker, depot::arena::pool::Cold};
use o3::depot::{
    arena::pool::{self, recycle, shared},
    capacity::Count,
};

#[test]
fn shares_and_recycles() {
    let pool = recycle::Store::<shared::Resident<_>>::try_new(Count::new(1)).expect("one slot");
    let slots = pool.vacancies();
    drop(slots.vacancy().expect("initial vacancy").reserve());
    let second = {
        let vacancy = slots.vacancy().expect("cancelled reservation");
        assert!(slots.vacancy().is_none());
        let slot = vacancy.reserve();
        assert!(slots.vacancy().is_none());
        let mut unique = slot.begin(String::from("terminal"));
        let address = ptr::from_ref(&*unique);
        unique.push_str(" cause");
        assert!(slots.vacancy().is_none());
        let first = unique.freeze();
        assert_eq!(address, ptr::from_ref(&*first));
        let second = first.try_clone().expect("second lease").shorten();
        assert!(ptr::eq(&*first, &*second));
        assert_eq!(first.as_str(), "terminal cause");
        assert!(slots.vacancy().is_none());
        second
    };
    assert!(slots.vacancy().is_none());
    assert_eq!(second.as_str(), "terminal cause");
    drop(second);
    let vacancy = slots.vacancy().expect("final lease released");
    assert_eq!(vacancy.reserve().commit(String::new()).as_str(), "");
}

#[test]
fn recovers_unique_owner() {
    let pool = recycle::Store::<shared::Resident<_>>::try_new(Count::new(1)).expect("one slot");
    let slots = pool.vacancies();
    let vacancy = slots.vacancy().expect("fresh slot");
    let lease = vacancy.reserve().commit(String::from("old"));
    let address = ptr::from_ref(&*lease);
    let second = lease.try_clone().expect("the second lease must fit");
    let second = second.try_unique().err().expect("rejected nonlast edge");
    assert_eq!(second.as_str(), "old");
    drop(second.try_clone().expect("the rejected edge still retains"));
    let edge = unsafe { lease.detach() };
    assert_eq!(ptr::from_ref(pool::raw::Shared::value(&edge)), address);
    assert_eq!(pool::raw::Shared::value(&edge), "old");
    assert!(slots.vacancy().is_none());
    // SAFETY: this exact unreleased edge and its original pool remain live.
    let lease = unsafe { pool::raw::Shared::attach(edge) };
    assert!(lease.into_unique().is_none());
    assert_eq!(second.as_str(), "old");
    assert!(slots.vacancy().is_none());

    let mut unique = second.try_unique().expect("last shared edge");
    unique.clear();
    unique.push_str("new");
    assert_eq!(address, ptr::from_ref(&*unique));
    assert!(slots.vacancy().is_none());
    let lease = unique.freeze();
    assert_eq!(lease.as_str(), "new");
    let mut unique = lease.into_unique().expect("last edge");
    assert_eq!(address, ptr::from_mut(&mut *unique).cast_const());
    drop(unique);
    assert!(slots.vacancy().is_some());
}

#[test]
fn publishes_pair() {
    let drops = Rc::new(Cell::new(Some(0)));
    let pool = recycle::Store::<shared::Resident<_>>::try_new(Count::new(1)).expect("one slot");
    let slots = pool.vacancies();
    {
        let vacancy = slots.vacancy().expect("fresh");
        let unique = vacancy.reserve().begin(Counted(Rc::clone(&drops)));
        assert!(Rc::ptr_eq(&unique.0, &drops));
        assert_eq!(drops.get(), Some(0));
    }
    assert_eq!(drops.get(), Some(1));
    let slot = slots.vacancy().expect("recycled").reserve();
    let (first, second) = slot.begin(Counted(Rc::clone(&drops))).freeze_pair();
    assert!(ptr::eq(&*first, &*second));
    assert!(slots.vacancy().is_none());
    assert!(first.into_unique().is_none());
    assert_eq!(drops.get(), Some(1));
    let (first, second) = second.into_unique().expect("last").freeze_pair();
    assert!(ptr::eq(&*first, &*second));
    drop(first);
    assert_eq!(drops.get(), Some(1));
    drop(second);
    assert_eq!(drops.get(), Some(2));
    assert!(slots.vacancy().is_some());
}

#[test]
fn shared_is_cold() {
    let pool = Cold::<shared::Resident<u64>>::try_new().expect("two slots");
    let slots = pool.0.vacancies();
    Tracker::assert_idle(|| {
        {
            let first = slots.vacancy().expect("fresh").reserve().commit(7);
            let second = first.try_clone().expect("second");
            assert_eq!(*first, 7);
            assert_eq!(*second, 7);
        }
        let vacancy = slots.vacancy().expect("recycled");
        {
            let (first, second) = vacancy.reserve().begin(0).freeze_pair();
            assert!(ptr::eq(&*first, &*second));
            assert_eq!(*first, 0);
            assert_eq!(*second, 0);
        }
        assert!(slots.vacancy().is_some());
    });
    pool.release();
}

#[test]
fn recycle_is_cold() {
    let store = Cold::<u64>::try_new().expect("two slots");
    let pool = &store.0;

    Tracker::assert_idle(|| {
        {
            let lease = pool.take().expect("a fresh recyclable pool has a slot");
            let address = ptr::from_ref(lease.get().get_ref());
            let detached = unsafe { lease.detach() };
            assert_eq!(detached.as_ptr().as_ptr().cast_const(), address);
            let mut lease = unsafe { detached.attach() };
            *lease.get_mut().get_mut() = 11;
            assert_eq!(*lease.get(), 11);
        }
        let lease = (pool.take()).expect("the released recyclable slot returns to the pool");
        assert_eq!(*lease.get(), 11);
        drop(unsafe { lease.detach() });
        let recycled = pool.take().expect("detached slot recycles");
        assert_eq!(*recycled.get(), 11);
        drop(recycled);
        assert!(pool.take().is_some());
    });
    store.release();
}
