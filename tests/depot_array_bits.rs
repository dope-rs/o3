pub mod common;

use std::{cell::Cell, mem, pin::pin, ptr};

use common::{
    Order,
    depot::{Index, arena::slab::external::Pinned},
};
use o3::depot::{
    array::{self, bits, raw::BitIndex as _},
    capacity::Limit,
};

#[test]
fn retains_native_domain() {
    assert_eq!(mem::size_of::<bits::Set<Index, 4>>(), 2);
    assert_eq!(mem::align_of::<bits::Set<Index, 4>>(), 2);
    for mask in 0_u16..16 {
        let mut set = Index::from_mask(mask);
        let size = mask.count_ones() as usize;
        assert_eq!(set.len().get(), size);
        assert_eq!(set.is_empty(), mask == 0);
        assert_eq!(set.complement().len().get(), 4 - size);
        match Limit::take_first(set) {
            None => assert_eq!(mask, 0),
            Some((first, rest, count)) => {
                assert_eq!(first.index(), mask.trailing_zeros() as usize);
                assert_eq!(count.get(), size);
                assert!(!rest.contains(first));
                assert!(rest.without(set).is_empty());
                assert_eq!(rest.len().get() + 1, count.get());
            }
        }
        let mut left = mask;
        while let Some(index) = set.first() {
            let expected = left.trailing_zeros() as usize;
            assert_eq!(index.index(), expected);
            assert_eq!(array::Index::<4>::from_bit(index).index(), expected);
            assert!(set.contains(index));
            assert_eq!(set.pop_first().expect("first bit").index(), expected);
            assert!(!set.contains(index));
            left &= left - 1;
            assert_eq!(set.len().get(), left.count_ones() as usize);
        }
        assert_eq!(left, 0);
        assert!(set.pop_first().is_none());
    }
}

#[test]
fn byte_index_roundtrip() {
    let mut set = bits::Set::<_, 16>::EMPTY;
    for index in array::Index::<16>::iter().rev() {
        set.insert(index);
    }
    for index in array::Index::<16>::iter() {
        assert_eq!(set.pop_first(), Some(index));
    }
    assert!(set.pop_first().is_none());
    let last = array::Index::<255>::from_index(&array::Vacancy::at::<254>());
    assert_eq!(array::Index::from_bit(last).index(), 254);
}

#[test]
fn preserves_set_operations() {
    for left in 0_u16..16 {
        let a = Index::from_mask(left);
        for right in 0_u16..16 {
            let b = Index::from_mask(right);
            for (mut set, expected) in [
                (a.union(b), left | right),
                (a.intersect(b), left & right),
                (a.without(b), left & !right),
            ] {
                let mut actual = 0_u16;
                for _ in 0..4 {
                    if let Some(index) = set.first() {
                        actual |= 1 << index.index();
                        set.remove(index);
                    }
                }
                assert_eq!((actual, set.is_empty()), (expected, true));
            }
        }
    }
}

#[test]
fn pinned_members() {
    let drops = Cell::new(0);
    let mut slots = pin!(bits::Slots::from([
        Pinned::new(&drops),
        Pinned::new(&drops)
    ]));
    slots.as_mut().advance();
    assert!(slots.as_mut().fresh().is_some());
    let first = slots.as_mut().fresh().expect("first");
    let hole = first.position();
    first.defer();
    slots.as_mut().advance();
    let mut second = slots.as_mut().fresh().expect("second");
    let index = second.position();
    assert_ne!(index, hole);
    let value = second.pin();
    value.address.set(ptr::from_ref(value.as_ref().get_ref()));
    second.pending(7);
    assert!(slots.as_mut().fresh().is_none());
    assert!(slots.as_mut().registered(hole).is_none());
    slots.as_mut().advance();
    let mut retry = slots.as_mut().fresh().expect("deferred");
    let value = retry.pin();
    value.address.set(ptr::from_ref(value.as_ref().get_ref()));
    assert_eq!(retry.complete(false), hole);
    slots
        .as_mut()
        .vacant()
        .expect("reuse")
        .insert(Pinned::new(&drops));
    let mut resumed = slots.as_mut().registered(index).expect("pending");
    let value = resumed.pin();
    assert!(ptr::eq(value.address.get(), value.as_ref().get_ref()));
    assert_eq!(*resumed.key(), 7);
    let (key, row) = slots
        .as_mut()
        .registered(index)
        .expect("still pending")
        .detach();
    assert_eq!(key, 7);
    assert_eq!(row.complete(true), index);
    assert!(slots.as_mut().registered(index).is_none());
    slots.as_mut().advance();
    assert!(slots.as_mut().vacant().is_none());
    let mut fresh = slots.as_mut().fresh().expect("replacement");
    let value = fresh.pin();
    value.address.set(ptr::from_ref(value.as_ref().get_ref()));
    fresh.pending(8);
    let (key, row) = slots.as_mut().cancel().expect("live");
    assert_eq!(key, Some(8));
    assert_eq!(row.complete(false), hole);
    assert!(!slots.is_ready());
    assert_eq!(drops.get(), 3);

    let order = Cell::new(Some(0));
    {
        let mut slots = pin!(bits::Slots::<_, _, 3>::default());
        for digit in 1..=3 {
            slots
                .as_mut()
                .vacant()
                .expect("room")
                .insert(Order(&order, digit));
        }
        slots.as_mut().advance();
        let (key, row) = slots.as_mut().cancel().expect("fresh");
        assert!(key.is_none());
        row.complete(false);
        slots
            .as_mut()
            .fresh()
            .expect("two")
            .pending(Order(&order, 4));
        assert_eq!(slots.len().get(), 2);
    }
    assert_eq!(order.get(), Some(1243));
}
