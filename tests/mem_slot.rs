pub mod common;

use std::{
    cell::Cell,
    hint,
    mem::{self, MaybeUninit},
    num::Wrapping,
    ptr,
};

use common::{
    Order,
    alloc::owner::{AlignedOrder, CALLS, ZstOrder},
};
use o3::{base::cell::region::Seed, depot::array::Drain, mem::slot};

#[test]
fn retained_borrow() {
    let drops = Cell::new(Some(0));
    let mut row = Order(&drops, 1);
    let mut loan = slot::Borrow::new(&mut row);
    let original = ptr::from_ref(loan.get());
    let inline = ptr::from_mut(&mut loan.get_mut().1);
    let pending = hint::black_box(loan);
    unsafe { *inline += 1 };
    let returned = pending.into_mut();
    assert_eq!(ptr::from_ref(returned), original);
    assert_eq!(returned.1, 2);
    let _ = slot::Borrow::new(returned);
    assert_eq!(drops.get(), Some(0));
    drop(row);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn grant_fills_or_refuses() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::<((Order<'_>, Order<'_>), ())>::uninit();
    let mut address = None;
    for refuse in [true, false] {
        let result = Seed::scope(&mut backing, |seed, backing| {
            let (mut grant, _, _) = slot::Vacant::new(backing).split(seed);
            let base = grant.as_mut_ptr().cast_const();
            let owner = grant.insert((Order(&drops, 1), Order(&drops, 2)));
            assert_eq!(ptr::from_ref(&*owner), base);
            if refuse {
                return Err(base);
            }
            assert_eq!(address, Some(base));
            let (pair, mut grant) = owner.take();
            assert_eq!(grant.as_mut_ptr().cast_const(), base);
            let owner = grant.insert(pair);
            assert_eq!(ptr::from_ref(&*owner), base);
            assert_eq!(drops.get(), Some(12));
            let fields = (ptr::from_ref(&owner.0), ptr::from_ref(&owner.1));
            let (first, second) = owner.split();
            assert_eq!(fields, (ptr::from_ref(&*first), ptr::from_ref(&*second)));
            drop(first);
            assert_eq!(drops.get(), Some(121));
            drop(second);
            Ok(())
        });
        address = result.err();
        assert_eq!(address.is_some(), refuse);
        assert_eq!(drops.get(), Some(if refuse { 12 } else { 1212 }));
    }
}

#[test]
fn pair_splits_and_joins() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::uninit();
    let base = backing.as_ptr();
    let (owner, fields) = Seed::scope(&mut (), |seed, ()| {
        let (partial, complete) = seed.split();
        let (first, _, _) = slot::Vacant::new(&mut backing).split(partial);
        drop(first.insert(Order(&drops, 1)));
        assert_eq!(drops.get(), Some(1));
        let (first, second, join) = slot::Vacant::new(&mut backing).split(complete);
        let second = second.insert(Order(&drops, 3));
        let first = first.insert(Order(&drops, 2));
        let fields = (ptr::from_ref(&*first), ptr::from_ref(&*second));
        (join.insert(first, second), fields)
    });
    assert!(ptr::eq(&*owner, base));
    assert_eq!(fields, (ptr::from_ref(&owner.0), ptr::from_ref(&owner.1)));
    assert_eq!(drops.get(), Some(1));
    drop(owner);
    assert_eq!(drops.get(), Some(123));
}

#[test]
fn splits_field_ownership() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::uninit();
    let owner = slot::Vacant::new(&mut backing).insert((Order(&drops, 1), Order(&drops, 2)));
    let fields = (ptr::from_ref(&owner.0), ptr::from_ref(&owner.1));
    let (first, second) = owner.split();
    assert_eq!(fields, (ptr::from_ref(&*first), ptr::from_ref(&*second)));
    let first = first.into_inner();
    drop(second);
    assert_eq!(drops.get(), Some(2));
    drop(first);
    assert_eq!(drops.get(), Some(21));
}

#[test]
fn product_source() {
    type Inner<'a> = slot::Product<Order<'a>, Order<'a>, usize, Order<'a>>;
    for (refuse, expected) in [(true, 4321), (false, 1234)] {
        let drops = Cell::new(Some(0));
        let mut backing = MaybeUninit::<slot::Product<u8, (), Order<'_>, Inner<'_>>>::uninit();
        let result = Seed::scope(&mut (), |seed, ()| {
            let (outer, inner) = seed.split();
            let (head, body, join) = slot::Vacant::new(&mut backing).fields(outer);
            let head = head.insert(Order(&drops, 1));
            let (mut first, rest) = body.first(inner);
            let address = first.as_mut_ptr().cast_const();
            let first = first.insert(Order(&drops, 2));
            let prefix = Order(&drops, 3);
            let tail = Order(&drops, 4);
            if refuse {
                return Err(7);
            }
            let owner = join.insert(1, (), head, rest.insert(first, prefix, 9, tail));
            assert!(ptr::eq(&owner.body.tag, address));
            assert_eq!(owner.body.head, 9);
            assert_eq!(drops.get(), Some(0));
            Ok(owner)
        });
        assert_eq!(result.err(), refuse.then_some(7));
        assert_eq!(drops.get(), Some(expected));
    }
}

#[test]
fn product_fields() {
    for (stage, expected) in [(0, 0), (1, 2), (2, 12), (3, 312)] {
        let drops = Cell::new(Some(0));
        let mut backing = MaybeUninit::<
            slot::Product<u8, Order<'_>, AlignedOrder<'_>, AlignedOrder<'_>>,
        >::uninit();
        Seed::scope(&mut (), |seed, ()| {
            let (head, mut body, join) = slot::Vacant::new(&mut backing).fields(seed);
            if stage == 0 {
                return;
            }
            let address = body.as_mut_ptr().cast_const();
            let body = body.insert(AlignedOrder(Order(&drops, 2)));
            if stage == 1 {
                return;
            }
            let head = head.insert(AlignedOrder(Order(&drops, 1)));
            if stage == 2 {
                return;
            }
            let owner = join.insert(7, Order(&drops, 3), head, body);
            let (tag, prefix, head, body) = owner.parts();
            assert_eq!(tag, 7);
            assert_eq!(ptr::from_ref(&*body), address);
            assert_eq!(drops.get(), Some(0));
            drop((prefix, head, body));
        });
        assert_eq!(drops.get(), Some(expected));
    }

    CALLS.set(0);
    let mut backing = MaybeUninit::<slot::Product<(), (), ZstOrder, ZstOrder>>::uninit();
    Seed::scope(&mut (), |seed, ()| {
        let (head, body, join) = slot::Vacant::new(&mut backing).fields(seed);
        let owner = join.insert((), (), head.insert(ZstOrder), body.insert(ZstOrder));
        assert_eq!(ptr::from_ref(&owner.head), ptr::from_ref(&owner.body));
    });
    assert_eq!(CALLS.get(), 2);
}

#[test]
fn packed_ranges() {
    for (len, splits, publish, expected) in [
        (0, 0..=0, false, 0),
        (1, 0..=1, false, 1),
        (2, 0..=2, false, 12),
        (3, 0..=3, false, 123),
        (3, 0..=2, true, 1234),
    ] {
        for split in splits {
            let drops = Cell::new(Some(0));
            let mut backing = MaybeUninit::<
                slot::Product<(), (), slot::Packed<Order<'_>, AlignedOrder<'_>, 3>, Order<'_>>,
            >::uninit();
            Seed::scope(&mut (), |seed, ()| {
                let (mut rows, meta, join) = slot::Vacant::new(&mut backing).fields(seed);
                let base = rows.as_mut_ptr().cast_const();
                let mut lead = rows.pack();
                for ordinal in 1..=split {
                    let place = lead.next().continue_value().expect("row");
                    lead = place.row(Order(&drops, ordinal));
                }
                if split == len {
                    return;
                }
                let first = lead.next().continue_value().expect("first outcome");
                let mut tail = first.insert(AlignedOrder(Order(&drops, split + 1)));
                for ordinal in split + 2..=len {
                    let place = tail.next().continue_value().expect("outcome");
                    tail = place.insert(AlignedOrder(Order(&drops, ordinal)));
                }
                if len < 3 {
                    drop(tail.next().continue_value().expect("unused place"));
                    return;
                }
                if !publish {
                    return;
                }
                let head = tail.next().break_value().expect("full pack");
                let Err((join, head)) = join.try_array(head) else {
                    panic!("outcome promoted to row");
                };
                assert_eq!(ptr::from_ref(&*head), base);
                let owner = join.insert((), (), head, meta.insert(Order(&drops, 4)));
                let moved = owner.into_inner();
                let (rows, outcomes) = moved.head.parts().expect("observed");
                assert!(rows.iter().map(|row| row.1).eq(1..=split));
                let suffix = outcomes.iter().map(|AlignedOrder(row)| row.1);
                assert!(suffix.eq(split + 1..=len));
                assert_eq!(drops.get(), Some(0));
            });
            assert_eq!(drops.get(), Some(expected));
        }
    }
}

#[test]
fn packed_array() {
    let drops = Cell::new(Some(0));
    let mut backing =
        MaybeUninit::<slot::Product<(), (), slot::Packed<Order<'_>, Order<'_>, 2>, ()>>::uninit();
    let address = backing.as_ptr().cast::<[Order<'_>; 2]>();
    for observed in [true, false] {
        Seed::scope(&mut backing, |seed, backing| {
            let (rows, _, join) = slot::Vacant::new(backing).fields(seed);
            if !observed {
                let unseen = rows.unobserved();
                assert!(unseen.parts().is_none());
                assert!(join.try_array(unseen).is_err());
                return;
            }
            let mut lead = rows.pack();
            for ordinal in 1..=2 {
                let place = lead.next().continue_value().expect("row");
                lead = place.row(Order(&drops, ordinal));
            }
            let head = lead.next().break_value().expect("full rows");
            let Ok(array) = join.try_array(head) else {
                panic!("complete rows refused");
            };
            assert!(ptr::eq(&*array, address));
            assert_eq!(array.each_ref().map(|row| row.1), [1, 2]);
            assert_eq!(drops.get(), Some(0));
        });
        assert_eq!(drops.get(), Some(12));
    }

    CALLS.set(0);
    for observed in [true, false] {
        let mut empty =
            MaybeUninit::<slot::Product<(), (), slot::Packed<ZstOrder, ZstOrder, 0>, ()>>::uninit();
        Seed::scope(&mut (), |seed, ()| {
            let (rows, _, join) = slot::Vacant::new(&mut empty).fields(seed);
            let head = if observed {
                rows.pack().next().break_value().expect("empty")
            } else {
                rows.unobserved()
            };
            let sizes = head.parts().map(|(a, b)| (a.len(), b.len()));
            assert_eq!(sizes, observed.then_some((0, 0)));
            assert_eq!(join.try_array(head).is_ok(), observed);
        });
    }
    assert_eq!(CALLS.get(), 0);
    let mut slots = MaybeUninit::<slot::Packed<ZstOrder, ZstOrder, 2>>::uninit();
    let lead = slot::Vacant::new(&mut slots).pack();
    let lead = lead.next().continue_value().expect("row").row(ZstOrder);
    let tail = lead
        .next()
        .continue_value()
        .expect("suffix")
        .insert(ZstOrder);
    let head = tail.next().break_value().expect("filled");
    let (rows, outcomes) = head.parts().expect("observed");
    assert_eq!((rows.len(), outcomes.len()), (1, 1));
    assert_eq!(rows.as_ptr(), outcomes.as_ptr());
    drop(head);
    assert_eq!(CALLS.get(), 2);
}

#[test]
fn wrapper_keeps_slot() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::uninit();
    let base = backing.as_ptr();
    let outer = slot::Vacant::new(&mut backing).insert(Wrapping(Order(&drops, 1)));
    assert!(ptr::eq(&*outer, base));
    assert_eq!(drops.get(), Some(0));
    drop(outer);
    assert_eq!(drops.get(), Some(1));
}

#[test]
fn drains_original_array() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::<[Order<'_>; 2]>::uninit();
    let base = backing.as_ptr().cast();
    let slot = slot::Vacant::new(&mut backing).insert([Order(&drops, 1), Order(&drops, 2)]);
    let mut items = Drain::from(slot);
    assert_eq!(items.as_mut_slice().as_ptr(), base);
    let first = items.next().expect("first");
    drop(items);
    assert_eq!(drops.get(), Some(2));
    drop(first);
    assert_eq!(drops.get(), Some(21));
}

#[test]
fn retains_or_forgets_owner() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::<Order<'_>>::uninit();
    let mut vacant = slot::Vacant::new(&mut backing);
    let pointer = vacant.get_mut().as_mut_ptr();
    unsafe {
        (&raw mut (*pointer).0).write(&drops);
        (&raw mut (*pointer).1).write(1);
    }
    let mut occupied = unsafe { slot::raw::Guard::assume_init(vacant) };
    occupied.get_mut().1 += 1;
    assert!(ptr::eq(&*occupied, pointer));
    assert_eq!(occupied.1, 2);
    let (value, mut vacant) = occupied.take();
    assert_eq!(vacant.get_mut().as_mut_ptr(), pointer);
    let vacant = vacant.insert(Order(&drops, 3)).into_uninit();
    assert_eq!(drops.get(), Some(0));
    let restored = unsafe { slot::raw::Guard::assume_init(vacant) };
    assert_eq!(restored.1, 3);
    mem::forget(restored);
    let replaced = slot::Vacant::new(&mut backing).insert(Order(&drops, 4));
    assert_eq!((value.1, replaced.1), (2, 4));
    drop(value);
    assert_eq!(drops.get(), Some(2));
    drop(replaced);
    assert_eq!(drops.get(), Some(24));
}

#[test]
fn storage_retains_value() {
    use o3::mem::raw::Storage;

    let drops = Cell::new(Some(0));
    let mut storage = Storage::new(7_u8);
    let mut slot = storage.clear().insert(Order(&drops, 1));
    let pointer = ptr::from_ref(slot.get());
    slot.get_mut().1 += 1;
    assert!(ptr::eq(slot.get(), pointer));
    let value = slot.into_mut();
    assert!(ptr::eq(value, pointer));
    value.1 += 1;
    let slot = storage.occupied().expect("borrowed owner");
    assert_eq!(slot.get().1, 3);
    let value = slot.take().0;
    assert!(storage.get().is_none());
    assert_eq!(drops.get(), Some(0));
    storage.insert(value);
    let _ = storage.clear();
    assert_eq!(drops.get(), Some(3));
    let vacant = storage.vacant().expect("returned capacity");
    let (value, vacant) = vacant.insert(Order(&drops, 4)).take();
    let slot = vacant.insert(value);
    assert_eq!(drops.get(), Some(3));
    hint::black_box(slot).clear();
    assert_eq!(*storage.metadata(), 7);
    assert!(storage.get().is_none());
    assert_eq!(drops.get(), Some(34));
    drop(storage);
    assert_eq!(drops.get(), Some(34));
}
