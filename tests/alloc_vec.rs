pub mod common;

use std::{cell, mem, num::NonZero, ptr};

use common::alloc::{AlignedZst, owner::Owner, system::Tracker};
use o3::alloc::{self, Error, Global, raw::Vacant};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn vec_owner() {
    let source = cell::Cell::new(7);
    let (built, activity) = Tracker::measure(|| Global.try_vec::<&cell::Cell<u64>>(3));
    let mut values = built.expect("borrowed vector allocation");
    let bytes = 3 * mem::size_of::<&cell::Cell<u64>>();
    assert_eq!(activity, [1, bytes, 0, 0]);
    assert_eq!(values.capacity(), 3);
    values.extend([&source; 3]);
    source.set(29);
    let freed = Tracker::begin();
    assert!(values.iter().all(|value| value.get() == 29));
    drop(values);
    freed.assert_freed(1, bytes);
}

#[test]
fn vec_admit() {
    for (size, error) in [(usize::MAX, Error::Overflow), (3, Error::Exhausted)] {
        let result =
            Tracker::assert_idle(|| Tracker::fail_after(0, || Global.try_vec::<u16>(size)));
        assert_eq!(result, Err(error));
    }
    let empty = Tracker::assert_idle(|| Tracker::fail_after(0, || Global.try_vec::<u64>(0)));
    let empty = empty.expect("empty vector needs no allocation");
    assert_eq!(empty.capacity(), 0);
    assert!(empty.as_ptr().is_aligned());
}

#[test]
fn plans_before_allocation() {
    use alloc::array::Plan;

    let plan = Tracker::assert_idle(|| Plan::<u16, usize>::try_reserve(4, 5));
    let plan = plan.expect("geometric layout");
    let values = plan.try_vec().expect("planned vector allocation");
    assert_eq!(values.capacity(), 8);
    assert!(values.is_empty());
    for (required, expected) in [(3, 4), (13, 13)] {
        let plan = Plan::<u16, usize>::try_reserve(4, required).expect("extent");
        assert_eq!(*plan.extent(), expected);
    }
    assert!(matches!(
        Plan::<u16, usize>::try_reserve(0, usize::MAX),
        Err(alloc::Overflow)
    ));
}

#[test]
fn reserves_zero_sized() {
    let mut values = Vec::<()>::new();
    Global
        .try_reserve(&mut values, usize::MAX)
        .expect("zero sized elements need no allocation");
    values.push(());
    assert_eq!(
        Global.try_reserve(&mut values, usize::MAX),
        Err(Error::Overflow)
    );
    assert_eq!(values.len(), 1);
}

#[test]
fn owns_utf8_string() {
    let source = "한글 🦀";
    let owned = Global.try_string(source).expect("UTF-8 string allocation");
    assert_eq!(owned.as_bytes(), source.as_bytes());
}

#[test]
fn growth_keeps_owners() {
    for (reserve, first, extra, grown) in [(false, 4, 3, 7), (true, 1, 1, 8)] {
        let drops = cell::Cell::new(Some(0));
        let mut values = Vec::new();
        Owner::grow(&mut values, first, reserve).expect("initial growth");
        assert_eq!(values.capacity(), 4);
        for value in 1..=4 {
            values.push(Owner::new(&drops, value));
        }
        let pointer = values.as_ptr();
        if reserve {
            Tracker::assert_idle(|| Global.try_reserve(&mut values, 0))
                .expect("existing capacity fits");
        }
        for (count, expected, capacity) in [
            (extra, Err(Error::Exhausted), 4),
            (extra, Ok(()), grown),
            (usize::MAX, Err(Error::Overflow), grown),
        ] {
            let result = if expected == Err(Error::Exhausted) {
                let failed = Tracker::assert_idle(|| {
                    Tracker::fail_after(0, || Owner::grow(&mut values, count, reserve))
                });
                assert_eq!(values.as_ptr(), pointer);
                failed
            } else {
                Owner::grow(&mut values, count, reserve)
            };
            assert_eq!(result, expected);
            assert_eq!(values.capacity(), capacity);
            assert!(values.iter().map(|owner| *owner.value).eq(1..=4));
            assert_eq!(drops.get(), Some(0));
        }
        drop(values);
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
        let mut values = Global.try_vec(1).expect("one owner slot");
        values.push(Owner::new(&drops, 1));
        let pointer = values.as_ptr();
        let error = Tracker::assert_idle(|| {
            Tracker::fail_after(0, || Vacant::try_one::<GEOMETRIC>(&mut values).err())
        });
        assert_eq!(error, Some(Error::Exhausted));
        assert_eq!(values.as_ptr(), pointer);
        assert_eq!(values.capacity(), 1);
        let failed: Result<(), alloc::Error> = Tracker::fail_after(1, || {
            let vacant = Vacant::try_one::<GEOMETRIC>(&mut values)?;
            let value = Global.try_box(2)?;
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
        let value = Owner::new(&drops, 2);
        Tracker::assert_idle(|| {
            Vacant::try_one::<GEOMETRIC>(&mut values)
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
    let error = Tracker::assert_idle(|| {
        Vacant::try_one::<GEOMETRIC>(&mut values)
            .expect("last zero-sized slot")
            .insert(());
        Vacant::try_one::<GEOMETRIC>(&mut values).err()
    });
    assert_eq!(values.len(), usize::MAX);
    assert_eq!(error, Some(Error::Overflow));
}

#[test]
fn vacancy_spare_only() {
    let mut values = Global.try_vec(1).expect("one slot");
    let full = Tracker::assert_idle(|| {
        Vacant::spare(&mut values)
            .expect("spare slot")
            .insert(1_u32);
        Vacant::spare(&mut values).is_none()
    });
    assert!(full);
    let pointer = values.as_ptr();
    let extra = NonZero::new(3).expect("nonzero extra");
    let failed = Tracker::fail_after(0, || Vacant::try_spare::<false>(&mut values, extra).err());
    assert_eq!(failed, Some(Error::Exhausted));
    assert_eq!(values.as_ptr(), pointer);
    Vacant::try_spare::<false>(&mut values, extra)
        .expect("three more slots")
        .insert(2);
    assert_eq!(values.capacity(), 4);
    let pointer = values.as_ptr();
    Tracker::assert_idle(|| Vacant::spare(&mut values).expect("grown slot").insert(3));
    assert_eq!(values.as_ptr(), pointer);
    assert_eq!(values, [1, 2, 3]);
}

#[test]
fn swap_preserves_owners() {
    let drops = cell::Cell::new(Some(0));
    let mut values = Global.try_vec(3).expect("three owners");
    for value in [1, 2, 3] {
        values.push(common::Owner {
            drops: common::Counted(&drops),
            value,
        });
    }
    let pointer = values.as_ptr();
    let capacity = values.capacity();
    let removed = Tracker::assert_idle(|| {
        [(1, Some(3)), (1, None), (0, None)].map(|(index, expected)| {
            let (removed, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, index) };
            assert_eq!(moved.map(|owner| owner.value), expected);
            if let Some(owner) = moved {
                assert_eq!(ptr::from_ref(owner), pointer.wrapping_add(index));
            }
            removed
        })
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
    Tracker::assert_idle(|| {
        // SAFETY: index zero is initialized in this exclusively borrowed nonempty vector.
        let (_, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, 0) };
        let moved = moved.expect("nonterminal zero-sized removal");
        assert!(ptr::from_ref(moved).is_aligned());
        // SAFETY: the first removal left usize::MAX - 1 initialized elements in this vector.
        let (_, moved) = unsafe { alloc::raw::VecExt::swap_remove(&mut values, usize::MAX - 2) };
        assert!(moved.is_none());
    });
    assert_eq!(values.len(), usize::MAX - 2);
}
