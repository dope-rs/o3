pub mod common;

use std::{mem, num::NonZero};

use common::{alloc::system::Tracker, depot::heap::Address};
use o3::depot::{
    self,
    arena::slab::{self, key},
    capacity::{self, Count},
    heap::keyed::{self, Entry},
    index::Initialized,
    queue::round,
    raw::Proof,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_source() {
    let count = capacity::Count::new(1);
    let mut source = slab::Store::<u64>::try_new(count).expect("source allocation");
    let heap = keyed::Min::<key::Handle, u64>::try_new(count);
    let mut heap = heap.expect("the heap owner must be available");

    let ((), allocs) = Tracker::measure(|| {
        for value in 0..4096 {
            let current = source
                .try_vacant()
                .expect("released source slot")
                .stage(value)
                .commit();
            let key = current.key();
            // SAFETY: both owners retain count, and current is the native occupied source.
            let slot = unsafe { depot::raw::Proof::new(((&mut heap, current), key)) }.into();
            let current = slot.replace(4096 - value);
            assert_eq!(*current.get(), value);
            let (stored, priority) = heap.peek().expect("replacement remains scheduled");
            assert!(stored == key);
            assert_eq!(*priority, 4096 - value);
            let current = if value % 2 == 0 {
                // SAFETY: the returned native source retains the same paired physical slot.
                let slot = unsafe { depot::raw::Proof::new(((&mut heap, current), key)) }.into();
                let current = slot.clear();
                assert!(heap.is_empty());
                current
            } else {
                current
            };
            assert_eq!(current.remove(), value);
        }
    });
    assert_eq!(allocs, [0; 4]);
    assert_eq!(heap.len(), 1);
    assert_eq!(source.len(), o3::depot::capacity::Count::EMPTY);
}

#[test]
fn projects_scheduled() {
    let count = capacity::Count::new(1);
    let mut heap = keyed::Min::<key::Handle, u64>::try_new(count).expect("retry heap");
    let mut source = round::Set::<u64>::try_new(count).expect("resident allocation");
    // SAFETY: source keys name this paired heap's identical fixed extent.
    let ((), allocs) = Tracker::measure(|| {
        for value in 0..4096 {
            let key = {
                let entry = source.try_vacant().expect("retired resident").insert(value);
                let key = entry.key();
                unsafe { Proof::<_, Initialized<()>>::new(((&mut heap, ()), key)) }
                    .replace(value + 7);
                key
            };
            let retry = heap.first_entry().expect("scheduled resident");
            assert!(retry.key() == key);
            // SAFETY: this fixture retains the idle resident and retires its heap entry first.
            let (mut entry, retry) = round::set::Occupied::from_live(unsafe {
                depot::raw::Proof::new(((&mut source, retry), key))
            });
            assert_eq!(retry.remove(), value + 7);
            assert_eq!(*entry.get(), value);
            *entry.get_mut() += 1;
            assert_eq!(*entry.get(), value + 1);
            entry.discard();
        }
    });
    assert_eq!(allocs, [0; 4]);
    assert!(heap.is_empty());
    assert_eq!(source.len(), o3::depot::capacity::Count::EMPTY);
}

#[test]
fn retains_generations() {
    let count = capacity::Count::new(2);
    let mut heap = keyed::Min::<key::Handle, u64>::try_new(count).expect("retry heap");
    let mut records = round::Set::<u64>::try_new(count).expect("source storage");
    // SAFETY: both owners retain this extent; all keys originate in these records.
    let first = records.try_vacant().expect("first vacant").insert(1);
    let first_id = first.key();
    first.insert();
    let second = records.try_vacant().expect("second vacant").insert(2);
    let other_id = second.key();
    second.insert();
    let ((), allocs) = Tracker::measure(|| {
        unsafe { Proof::<_, Initialized<()>>::new(((&mut heap, ()), first_id)) }.replace(10);
        unsafe { Proof::<_, Initialized<()>>::new(((&mut heap, ()), other_id)) }.replace(20);
        let entry = round::Set::try_entry(unsafe { Proof::new((&mut records, first_id)) });
        let entry = entry.expect("the occupied source must be available");
        let entry = round::set::Reuse::try_from(entry);
        let entry = entry
            .map_err(|entry| entry.key())
            .expect("the reusable source must be available");
        let (entry, prior) = entry.replace(3);
        assert_eq!(prior, 1);
        let next = entry.key();
        assert!(next != first_id);
        unsafe { Proof::<_, Initialized<()>>::new(((&mut heap, ()), next)) }.replace(30);
        let first = heap.first_entry().expect("minimum");
        assert!(first.key() == other_id);
        assert_eq!(first.remove(), 20);
        unsafe { Proof::<_, Initialized<()>>::new(((&mut heap, ()), first_id)) }.retire();
        let last = heap.first_entry().expect("new generation retained");
        assert!(last.key() == next);
        assert_eq!(last.remove(), 30);
        assert!(heap.is_empty());
        assert_eq!(*entry.into_mut(), 3);
        assert!(round::Set::contains(unsafe {
            Proof::new((&records, next))
        }));
        assert!(!round::Set::contains(unsafe {
            Proof::new((&records, first_id))
        }));
        assert!(
            matches!(round::Set::try_entry(unsafe { Proof::new((&mut records, first_id)) }), Err((key, key::Observation::Generation { actual }))
            if key == first_id && actual == next.generation())
        );
    });
    assert_eq!(allocs, [0; 4]);
}

#[test]
fn classifies_bound_state() {
    let count = capacity::Count::new(1);
    let mut records = round::Set::<u64, (), 2>::try_new(count).expect("source storage");
    // SAFETY: every observation retains its exact owner's physical slot.
    let first = records.try_vacant().expect("first vacancy").insert(1);
    let key = first.key();
    first.discard();
    assert!(
        matches!(round::Set::try_entry(unsafe { Proof::new((&mut records, key)) }), Err((seen, key::Observation::Free { actual }))
        if seen == key && actual.get() == 2)
    );
    mem::forget(records.try_vacant().expect("next reservation"));
    assert!(
        matches!(round::Set::try_entry(unsafe { Proof::new((&mut records, key)) }), Err((seen, key::Observation::Reserved { actual }))
        if seen == key && actual.get() == 2)
    );

    let mut records = round::Set::<u64, (), 1>::try_new(count).expect("retiring storage");
    let last = records.try_vacant().expect("last vacancy").insert(2);
    let key = last.key();
    last.discard();
    assert!(
        matches!(round::Set::try_entry(unsafe { Proof::new((&mut records, key)) }), Err((seen, key::Observation::Retired { actual, retired: () }))
        if seen == key && actual == key.generation())
    );
}

#[test]
fn retains_identity() {
    let first = Address {
        index: 0,
        generation: NonZero::<u8>::MIN,
    };
    let next = Address {
        generation: first.generation.checked_add(1).expect("second generation"),
        ..first
    };
    let mut heap =
        keyed::Min::<Address, u8>::try_new(Count::new(1)).expect("one complete identity fits");
    let vacant = match heap.entry(first).expect("first physical index fits") {
        Entry::Vacant(vacant) => vacant,
        state => {
            assert!(matches!(state, Entry::Vacant(_)));
            return;
        }
    };
    vacant.insert(7);
    let entry = heap
        .first_entry()
        .expect("the complete identity is retained");
    assert_eq!(entry.key(), first);
    assert_eq!(*entry.priority(), 7);
    let conflict = match heap.entry(next).expect("same physical index fits") {
        Entry::Conflict(conflict) => conflict,
        state => {
            assert!(matches!(state, Entry::Conflict(_)));
            return;
        }
    };
    assert_eq!(conflict.requested(), next);
    assert_eq!(conflict.current(), first);
    let outside = Address { index: 1, ..next };
    let error = {
        let result = heap.entry(outside);
        assert!(result.is_err(), "outside the physical extent");
        match result {
            Err(error) => error,
            Ok(_) => return,
        }
    };
    assert_eq!(error.key(), outside);
    assert_eq!(error.capacity(), 1);
    let entry = heap
        .first_entry()
        .expect("a failed lookup preserves the occupant");
    assert_eq!(entry.key(), first);
    assert_eq!(entry.remove(), 7);
    assert!(heap.is_empty());
}
