pub mod common;

use std::{
    cell::Cell,
    mem::{forget, transmute},
    ptr,
};

use common::mem::Target;
use o3::mem::{self, raw::Edge as _, rc};

#[test]
fn transfers_raw_edge() {
    let finished = Cell::new(Some(0));
    let owner = Target::<usize>::try_owner(&finished).expect("owner allocation");
    let pointer = owner.into_raw();
    assert_eq!(finished.get(), Some(0));
    // SAFETY: into_raw transferred this exact live edge without releasing it.
    let owner = unsafe { mem::raw::Owner::from_raw(pointer) };
    assert_eq!(owner.value, 17);
    let other = owner.try_clone().expect("second edge");
    drop(owner);
    assert_eq!(finished.get(), Some(0));
    assert_eq!(other.value, 17);
    drop(other);
    assert_eq!(finished.get(), Some(1));
}

#[test]
fn forgotten_edge_retains() {
    let finished = Cell::new(Some(0));
    let pointer = {
        let owner = Target::<u32>::try_owner(&finished).expect("owner allocation");
        let other = owner.try_clone().expect("second edge");
        assert_eq!(owner.as_ptr(), other.as_ptr());
        assert_eq!(owner.value, 17);
        let pointer = other.as_ptr();
        forget(other);
        pointer
    };
    assert_eq!(finished.get(), Some(0));
    // SAFETY: the forgotten edge still owns this exact initialized allocation.
    {
        let retained = unsafe { mem::raw::Owner::from_raw(pointer) };
        assert_eq!(retained.value, 17);
    }
    assert_eq!(finished.get(), Some(1));
}

#[test]
fn keeps_exhausted_owner() {
    let finished = Cell::new(Some(0));
    // SAFETY: Count is transparent over u32; the remaining edges model forgotten owners.
    let refs = unsafe { transmute::<u32, mem::raw::Count>(u32::MAX - 1) };
    let target = Box::new(Target::new(refs, 23, &finished));
    let pointer = ptr::NonNull::from(Box::leak(target));
    // SAFETY: this is one live edge in the modelled domain.
    let owner = unsafe { mem::raw::Owner::from_raw(pointer) };
    for _ in 0..2 {
        let last = owner.try_clone().expect("last available edge");
        assert!(matches!(owner.try_clone(), Err(rc::Error::Exhausted)));
        assert_eq!(owner.value, 23);
        drop(last);
        assert_eq!(finished.get(), Some(0));
    }
    let pointer = owner.into_raw();
    // SAFETY: the test retires its complete synthetic domain after disarming the owner.
    let target = unsafe { Box::from_raw(pointer.as_ptr()) };
    assert_eq!(target.value, 23);
}

#[test]
fn tracks_ref_transitions() {
    let finished = Cell::new(None);
    let edge = Target::<u32>::new(mem::raw::Count::empty(), 0, &finished);
    assert!(mem::raw::Edge::is_empty(&edge));
    // SAFETY: this test exclusively owns the empty raw count.
    unsafe { mem::raw::Edge::activate(&edge) };
    assert!(mem::raw::Edge::is_unique(&edge));
    // SAFETY: the test owns the live edge used to create a second edge.
    assert_eq!(unsafe { mem::raw::Edge::try_retain(&edge) }, Ok(()));
    assert!(!mem::raw::Edge::is_unique(&edge));
    // SAFETY: the test owns both edges and consumes one here.
    assert!((unsafe { mem::raw::Edge::release(&edge) }) == (rc::Release::Shared));
    assert!(mem::raw::Edge::is_unique(&edge));
    // SAFETY: the test consumes its final edge.
    assert!((unsafe { mem::raw::Edge::release(&edge) }) == (rc::Release::Last));
    assert!(mem::raw::Edge::is_empty(&edge));

    // SAFETY: the final release above returned exclusive empty ownership.
    unsafe { mem::raw::Edge::activate(&edge) };
    assert!(mem::raw::Edge::is_unique(&edge));
    // SAFETY: the reactivated count has exactly one edge, owned by this test.
    unsafe { mem::raw::Edge::retire(&edge) };
    assert!(mem::raw::Edge::is_empty(&edge));

    assert!(Target::<u32>::new(mem::raw::Count::one(), 0, &finished).is_unique());
}

#[test]
fn preserves_usize_domain() {
    let finished = Cell::new(None);
    for (count, expected) in [
        (u32::MAX as usize, Ok(())),
        (usize::MAX, Err(rc::Error::Exhausted)),
    ] {
        let refs = unsafe { transmute::<usize, mem::raw::Count<usize>>(count) };
        let edge = Target::new(refs, 0, &finished);
        assert_eq!(unsafe { edge.try_retain() }, expected);
        assert!(unsafe { edge.release() } == rc::Release::Shared);
        if expected.is_err() {
            assert_eq!(unsafe { edge.try_retain() }, Ok(()));
        }
    }
}
