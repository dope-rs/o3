pub mod common;

use std::{cell, mem, num::NonZero, ptr};

use common::alloc::{AlignedZst, owner::Owner, system::Tracker};
use o3::alloc::{self, BoxExt, Error, StrExt, VecExt};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn vec_owner() {
    let source = cell::Cell::new(7);
    let (built, activity) = Tracker::measure(|| Vec::<&cell::Cell<u64>>::try_new(3));
    let mut values = built.expect("borrowed vector allocation");
    let bytes = 3 * mem::size_of::<&cell::Cell<u64>>();
    assert_eq!(activity, [1, bytes, 0, 0]);
    assert_eq!(values.capacity(), 3);
    values.extend([&source; 3]);
    source.set(29);
    let ((), activity) = Tracker::measure(move || {
        assert!(values.iter().all(|value| value.get() == 29));
    });
    assert_eq!(activity, [0, 0, 1, bytes]);
}

#[test]
fn vec_admit() {
    let (overflow, activity) =
        Tracker::activity(|| Tracker::fail_after(0, || Vec::<u16>::try_new(usize::MAX)));
    assert!(matches!(overflow, Err(alloc::Error::Overflow)));
    activity.assert_idle();
    let (failed, activity) =
        Tracker::activity(|| Tracker::fail_after(0, || Vec::<u16>::try_new(3)));
    assert!(matches!(failed, Err(alloc::Error::Exhausted)));
    activity.assert_idle();
    let (empty, activity) = Tracker::activity(|| Tracker::fail_after(0, || Vec::<u64>::try_new(0)));
    let empty = empty.expect("empty vector needs no allocation");
    activity.assert_idle();
    assert_eq!(empty.capacity(), 0);
    assert_eq!(empty.as_ptr().addr() % mem::align_of::<u64>(), 0);
}

#[test]
fn plans_before_allocation() {
    use alloc::array::Plan;

    let plan = Tracker::assert_idle(|| Plan::<u16, usize>::try_reserve(4, 5));
    let plan = plan.expect("geometric layout");
    let values = plan.try_vec().expect("planned vector allocation");
    assert_eq!(values.capacity(), 8);
    assert!(values.is_empty());
    assert_eq!(
        *Plan::<u16, usize>::try_reserve(4, 3)
            .expect("existing capacity")
            .extent(),
        4
    );
    assert_eq!(
        *Plan::<u16, usize>::try_reserve(4, 13)
            .expect("required extent")
            .extent(),
        13
    );
    assert!(matches!(
        Plan::<u16, usize>::try_reserve(0, usize::MAX),
        Err(alloc::Overflow)
    ));
}

#[test]
fn reserves_zero_sized() {
    let mut values = Vec::<()>::new();
    VecExt::try_reserve(&mut values, usize::MAX).expect("zero sized elements need no allocation");
    values.push(());
    assert_eq!(
        VecExt::try_reserve(&mut values, usize::MAX),
        Err(Error::Overflow)
    );
    assert_eq!(values.len(), 1);
}

#[test]
fn owns_utf8_string() {
    let source = "한글 🦀";
    let owned = source.try_to_owned().expect("UTF-8 string allocation");
    assert_eq!(owned.as_bytes(), source.as_bytes());
}

#[test]
fn growth_keeps_owners() {
    for reserve in [false, true] {
        let drops = cell::Cell::new(Some(0));
        {
            let mut values = Vec::new();
            if reserve {
                VecExt::try_reserve(&mut values, 1).expect("initial geometric growth");
            } else {
                values.try_grow(4).expect("initial exact growth");
            }
            assert_eq!(values.capacity(), 4);
            for value in 1..=4 {
                values.push(Owner {
                    drops: &drops,
                    value: Box::new(value),
                });
            }
            let pointer = values.as_ptr();
            if reserve {
                Tracker::assert_idle(|| VecExt::try_reserve(&mut values, 0))
                    .expect("existing capacity fits");
            }
            let (failed, activity) = Tracker::activity(|| {
                Tracker::fail_after(0, || {
                    if reserve {
                        VecExt::try_reserve(&mut values, 1)
                    } else {
                        values.try_grow(3)
                    }
                })
            });
            assert_eq!(failed, Err(Error::Exhausted));
            activity.assert_idle();
            assert_eq!(values.as_ptr(), pointer);
            assert_eq!(values.capacity(), 4);
            assert!(values.iter().map(|owner| *owner.value).eq(1..=4));
            assert_eq!(drops.get(), Some(0));
            if reserve {
                VecExt::try_reserve(&mut values, 1).expect("geometric growth");
            } else {
                values.try_grow(3).expect("exact growth");
            }
            let grown = if reserve { 8 } else { 7 };
            assert_eq!(values.capacity(), grown);
            assert!(values.iter().map(|owner| *owner.value).eq(1..=4));
            let overflow = if reserve {
                VecExt::try_reserve(&mut values, usize::MAX)
            } else {
                values.try_grow(usize::MAX)
            };
            assert_eq!(overflow, Err(Error::Overflow));
            assert_eq!(values.capacity(), grown);
            assert!(values.iter().map(|owner| *owner.value).eq(1..=4));
            assert_eq!(drops.get(), Some(0));
        }
        assert_eq!(drops.get(), Some(1234));
    }
}

#[test]
fn vacancy_preserves_owners() {
    check_vacancy::<true>(4);
    check_vacancy::<false>(2);
}

fn check_vacancy<const GEOMETRIC: bool>(capacity: usize) {
    let drops = cell::Cell::new(Some(0));
    {
        let mut values = Vec::try_new(1).expect("one owner slot");
        values.push(Owner {
            drops: &drops,
            value: Box::new(1),
        });
        let pointer = values.as_ptr();
        let (error, activity) = Tracker::activity(|| {
            Tracker::fail_after(0, || values.try_vacant::<GEOMETRIC>().err())
        });
        assert_eq!(error, Some(Error::Exhausted));
        activity.assert_idle();
        assert_eq!(values.as_ptr(), pointer);
        assert_eq!(values.capacity(), 1);
        let failed: Result<(), alloc::Error> = Tracker::fail_after(1, || {
            let vacant = values.try_vacant::<GEOMETRIC>()?;
            let value = BoxExt::try_new(2)?;
            vacant.insert(Owner {
                drops: &drops,
                value,
            });
            Ok(())
        });
        assert_eq!(failed, Err(Error::Exhausted));
        assert_eq!(values.capacity(), capacity);
        assert_eq!(values.len(), 1);
        assert_eq!(*values[0].value, 1);

        let pointer = values.as_ptr();
        let value = Owner {
            drops: &drops,
            value: Box::new(2),
        };
        Tracker::assert_idle(|| {
            values.try_vacant::<GEOMETRIC>()
                .expect("existing slot")
                .insert(value)
        });
        assert_eq!(values.as_ptr(), pointer);
        assert!(values.iter().map(|owner| *owner.value).eq([1, 2]));
        assert_eq!(drops.get(), Some(0));
    }
    assert_eq!(drops.get(), Some(12));
}

#[test]
fn vacancy_zero_sized() {
    check_zst::<true>();
    check_zst::<false>();
}

fn check_zst<const GEOMETRIC: bool>() {
    let mut values = vec![(); usize::MAX - 1];
    let (error, activity) = Tracker::activity(|| {
        values
            .try_vacant::<GEOMETRIC>()
            .expect("last zero-sized slot")
            .insert(());
        values.try_vacant::<GEOMETRIC>().err()
    });
    assert_eq!(values.len(), usize::MAX);
    assert_eq!(error, Some(Error::Overflow));
    activity.assert_idle();
}

#[test]
fn vacancy_spare_only() {
    let mut values = Vec::try_new(1).expect("one slot");
    let (full, activity) = Tracker::activity(|| {
        values.vacant().expect("spare slot").insert(1_u32);
        values.vacant().is_none()
    });
    assert!(full);
    activity.assert_idle();
    let pointer = values.as_ptr();
    let extra = NonZero::new(3).expect("nonzero extra");
    let failed = Tracker::fail_after(0, || values.try_spare::<false>(extra).err());
    assert_eq!(failed, Some(Error::Exhausted));
    assert_eq!(values.as_ptr(), pointer);
    values
        .try_spare::<false>(extra)
        .expect("three more slots")
        .insert(2);
    assert_eq!(values.capacity(), 4);
    let pointer = values.as_ptr();
    Tracker::assert_idle(|| values.vacant().expect("grown slot").insert(3));
    assert_eq!(values.as_ptr(), pointer);
    assert_eq!(values, [1, 2, 3]);
}

#[test]
fn swap_preserves_owners() {
    let drops = cell::Cell::new(Some(0));
    let mut values = Vec::try_new(3).expect("three owners");
    for value in [1, 2, 3] {
        values.push(common::Owner {
            drops: common::Counted(&drops),
            value,
        });
    }
    let pointer = values.as_ptr();
    let capacity = values.capacity();
    let removed = Tracker::assert_idle(|| {
        // SAFETY: index one is initialized in this exclusively borrowed three-element vector.
        let (first, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, 1) };
        let moved = moved.expect("tail moves into the middle");
        assert_eq!(moved.value, 3);
        assert_eq!(ptr::from_ref(moved), pointer.wrapping_add(1));
        // SAFETY: index one is the initialized tail of the same shortened vector.
        let (second, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, 1) };
        assert!(moved.is_none());
        // SAFETY: index zero is the same vector's sole remaining initialized element.
        let (last, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, 0) };
        assert!(moved.is_none());
        [first, second, last]
    });
    assert_eq!(removed.each_ref().map(|owner| owner.value), [2, 3, 1]);
    assert!(values.is_empty());
    assert_eq!(values.as_ptr(), pointer);
    assert_eq!(values.capacity(), capacity);
    drop(values);
    assert_eq!(drops.get(), Some(0));
    drop(removed);
    assert_eq!(drops.get(), Some(3));
}

#[test]
fn swap_zero_sized() {
    let mut values = Vec::from([AlignedZst; usize::MAX]);
    let ((), counts) = Tracker::activity(|| {
        // SAFETY: index zero is initialized in this exclusively borrowed nonempty vector.
        let (_, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, 0) };
        let moved = moved.expect("nonterminal zero-sized removal");
        assert_eq!(
            ptr::from_ref(moved).addr() % mem::align_of::<AlignedZst>(),
            0
        );
        // SAFETY: the first removal left usize::MAX - 1 initialized elements in this vector.
        let (_, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, usize::MAX - 2) };
        assert!(moved.is_none());
    });
    assert_eq!(values.len(), usize::MAX - 2);
    counts.assert_idle();
}
