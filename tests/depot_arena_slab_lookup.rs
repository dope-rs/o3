pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::array;

use common::{
    alloc::system::Tracker,
    depot::arena::slab::external::{Epoch, Generation, Wide},
};
use o3::depot::{
    arena::slab::{
        self,
        external::{self, errors, shared},
        key::{self, Observation},
        lookup,
    },
    capacity,
};

#[test]
fn rejects_observed_state() {
    let capacity = capacity::Count::new(1);
    let mut table = slab::Store::<u32, (), 2>::try_new(capacity).expect("one slot");
    let actual = key::Generation::MIN;
    let first = key::Handle::from_parts(key::Parts::new(0, actual));
    let free = table.try_get(first).expect_err("free slot");
    assert_eq!(free.into_parts(), (first, Observation::Free { actual }));
    for index in [1, u32::MAX] {
        let outside = key::Handle::from_parts(key::Parts::new(index, actual));
        let error = table.try_get(outside).expect_err("outside slab");
        assert_eq!(
            error.into_parts(),
            (outside, Observation::Index { capacity })
        );
    }

    assert_eq!(table.insert(11), Ok(first));
    assert_eq!(table.remove(first), Some(11));
    let second = table.insert(13).expect("recycled slot");
    let actual = second.generation();
    let stale = table.try_get(first).expect_err("superseded key");
    assert_eq!(
        stale.into_parts(),
        (first, Observation::Generation { actual })
    );
    assert!(matches!(table.try_get(second), Ok(&13)));
    let mut selected = table.try_entry(second).expect("current identity");
    *selected.get_mut() += 4;
    assert_eq!(selected.get(), &17);
    assert_eq!(selected.remove(), 17);

    let retired = table.try_get(second).expect_err("retired slot");
    let (index, epoch, seen) = retired.observation();
    assert_eq!((index, epoch), (second.index(), actual.nonzero()));
    assert_eq!(
        seen,
        Observation::Retired {
            actual,
            retired: &()
        }
    );
    assert_eq!(
        retired.into_parts(),
        (
            second,
            Observation::Retired {
                actual,
                retired: ()
            }
        )
    );
}

#[test]
fn retains_free_links() {
    let result = slab::Store::<u32, (), 3, false, 2>::try_new(capacity::Count::new(8));
    let mut table = result.expect("required fixture outcome");
    let mut keys: [key::Handle<(), 3>; 8] = array::from_fn(|index| {
        key::Handle::from_parts(key::Parts::new(index as u32, key::Generation::MIN))
    });
    for index in [2, 0, 5, 7, 1, 6, 4, 3] {
        let vacant = table.vacant_at(index);
        let vacant = vacant.expect("assertion failed: vacant.is_some()");
        let selected = vacant.stage(index).commit();
        assert!((selected.key()) == (keys[index as usize]));
        assert_eq!(*selected.get(), index);
    }
    assert!((table.len()) == (capacity::Count::new(8)));
    for index in [1, 6, 2, 5] {
        {
            let selected = (table.try_entry(keys[index]))
                .expect("slab key must retain its original slot observation");

            assert_eq!(selected.remove(), index as u32)
        }
    }
    assert!((table.len()) == (capacity::Count::new(4)));
    for index in [5, 2, 1, 6] {
        let old = keys[index];
        {
            let vacant = table.vacant_at(index as u32);
            let vacant = vacant.expect("assertion failed: vacant.is_some()");
            let selected = vacant.stage(index as u32).commit();
            keys[index] = selected.key();
        }
        let seen = Observation::Generation {
            actual: keys[index].generation(),
        };
        assert!(
            table
                .try_entry(old)
                .is_err_and(|error| error.into_parts() == (old, seen))
        );
    }
    for (index, key) in keys.into_iter().enumerate() {
        assert_eq!(table.try_get(key).ok(), Some(&(index as u32)));
    }
    table.clear();
    assert_eq!(table.len(), o3::depot::capacity::Count::EMPTY);
    for _ in 0..8 {
        table.insert(99).as_ref().expect("required fixture outcome");
    }
    assert!((table.len()) == (capacity::Count::new(8)));
    assert!((table.insert(100)) == (Err(100)));
}

#[test]
fn splits_disjoint_slots() {
    let mut table =
        (slab::Store::<u32>::try_new(capacity::Count::new(3))).expect("three-slot backing");
    let first = (table.insert(11)).expect("occupied predecessor");
    let actual = first.generation();
    for (index, expected) in [
        (1, Observation::Reserved { actual }),
        (2, Observation::Free { actual }),
        (
            3,
            Observation::Index {
                capacity: capacity::Count::new(3),
            },
        ),
    ] {
        let vacant = (table.try_vacant()).expect("reservation returned after every rejection");
        let attempt = key::Handle::from_parts(key::Parts::new(index, actual));
        assert!(
            vacant
                .try_split(attempt)
                .is_err_and(|error| error.into_parts() == (attempt, expected))
        );
        assert!((table.len()) == (capacity::Count::new(1)));
    }
    let ((), counts) = Tracker::measure(|| {
        let vacant = (table.try_vacant()).expect("unissued reservation remains reusable");
        let (vacant, mut held) =
            (vacant.try_split(first)).expect("slab key must retain its original slot observation");

        let previous = held.get_mut();
        let mut inserted = vacant.stage(17).commit();
        assert_eq!(inserted.key().index(), 1);
        assert!((inserted.key().generation()) == (key::Generation::MIN));
        *inserted.get_mut() = 23;
        *previous = 19;
        assert_eq!(held.remove(), 19);
        let (vacant, value) = inserted.take();
        let restored = vacant.insert(value + 1);
        assert_eq!(restored.remove(), 24);
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(table.len(), o3::depot::capacity::Count::EMPTY);
}

#[test]
fn rejects_stale_split() {
    let mut table =
        (slab::Store::<u32, (), 2>::try_new(capacity::Count::new(2))).expect("two-slot backing");
    let first = (table.insert(11)).expect("first generation");
    assert_eq!(table.remove(first), Some(11));
    let last = (table.insert(13)).expect("last generation");
    let vacant = (table.try_vacant()).expect("other physical slot");
    let actual = last.generation();
    assert!(
        vacant
            .try_split(first)
            .is_err_and(|error| error.into_parts() == (first, Observation::Generation { actual }))
    );
    assert_eq!(table.remove(last), Some(13));
    let vacant = (table.try_vacant()).expect("rejected split returned the reservation");
    assert!(vacant.try_split(last).is_err_and(|error| error.into_parts()
        == (
            last,
            Observation::Retired {
                actual,
                retired: ()
            }
        )));
    table.insert(17).as_ref().expect("required fixture outcome");
}

#[test]
fn rejects_absence() {
    let storage = (shared::Storage::<usize, Epoch>::try_new(capacity::Count::new(1)))
        .expect("shared storage allocation");
    let key = external::Key::new(0, Epoch::MIN);
    assert!(matches!(
        storage.try_entry(key),
        Err(errors::Lookup::Physical { key: seen, cause: lookup::Error::Free { index: 0 } })
            if seen == key
    ));
    let key = external::Key::new(1, Epoch::MIN);
    assert!(matches!(
        storage.try_entry(key),
        Err(errors::Lookup::Physical {
            key: seen,
            cause: lookup::Error::Index { index: 1, capacity },
        }) if seen == key && capacity == capacity::Count::new(1)
    ));
}

#[test]
fn excludes_before_identity() {
    let mut table = external::Exclusive::<(), Wide, (), 2>::try_new(capacity::Count::new(5))
        .expect("odd partitioned extent");
    let mut finite = external::Exclusive::<(), Generation, (), 2>::try_new(capacity::Count::new(2))
        .expect("two partitioned slots");
    let ((), counts) = Tracker::measure(|| {
        for (range, excluded, expected) in [
            (0..5, 0, 1),
            (0..3, 1, 0),
            (3..5, 3, 4),
            (1..4, 1, 2),
            (4..u32::MAX, 0, 4),
            (0..5, u32::MAX, 2),
            (0..u32::MAX, 2, 0),
            (3..u32::MAX, 4, 3),
        ] {
            let entry = table
                .try_except(range, excluded)
                .expect("eligible free member")
                .reserve();
            assert_eq!(entry.key().index(), expected);
        }
        for (range, excluded) in [(0..0, 0), (2..3, 2), (5..u32::MAX, 0)] {
            assert!(matches!(
                table.try_except(range, excluded),
                Err(slab::Vacancy::Full)
            ));
        }
        for epoch in 1..=3 {
            drop(
                finite
                    .try_except(0..2, 0)
                    .expect("unissued grant can be cancelled"),
            );
            let entry = finite
                .try_except(0..2, 0)
                .expect("cancellation preserves the logical cursor")
                .reserve();
            let key = entry.key();
            assert_eq!((key.index(), key.generation().get()), (1, epoch));
            entry.commit(());
            assert!(matches!(
                finite.try_except(0..2, 0),
                Err(slab::Vacancy::Full)
            ));
            finite.occupied(key).expect("committed neighbor").remove();
        }
        assert!(matches!(
            finite.try_except(0..1, 0),
            Err(slab::Vacancy::Full)
        ));
        assert!(matches!(
            finite.try_except(0..2, 0),
            Err(slab::Vacancy::IdentityExhausted)
        ));
        assert!(matches!(
            finite.try_grant(),
            Err(slab::Vacancy::IdentityExhausted)
        ));
    });
    assert_eq!(counts, [0; 4]);
}
