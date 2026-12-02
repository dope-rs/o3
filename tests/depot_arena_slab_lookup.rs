pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::array;

use common::alloc::system::Tracker;
use o3::depot::{
    arena::slab::{
        self,
        external::{self, errors, shared},
        key::{self, Generation, Observation},
        lookup,
    },
    capacity,
};

#[test]
fn rejects_observed_state() {
    let capacity = capacity::Count::new(1);
    let mut table = slab::Store::<u32, (), 2>::try_new(capacity).expect("one slot");
    let actual = Generation::MIN;
    let first = key::Handle::from_parts(key::Parts::new(0, actual));
    let free = slab::Occupied::try_new(&mut table, first)
        .err()
        .expect("free slot");
    assert_eq!(free.into_parts(), (first, Observation::Free { actual }));
    for index in [1, u32::MAX] {
        let outside = key::Handle::from_parts(key::Parts::new(index, actual));
        let error = slab::Occupied::try_new(&mut table, outside)
            .err()
            .expect("outside slab");
        assert_eq!(
            error.into_parts(),
            (outside, Observation::Index { capacity })
        );
    }

    assert_eq!(table.insert(11), Ok(first));
    assert_eq!(table.remove(first), Some(11));
    let second = table.insert(13).expect("recycled slot");
    let actual = second.generation();
    let stale = slab::Occupied::try_new(&mut table, first)
        .err()
        .expect("superseded key");
    assert_eq!(
        stale.into_parts(),
        (first, Observation::Generation { actual })
    );
    let mut selected = slab::Occupied::try_new(&mut table, second).expect("current identity");
    assert_eq!(selected.get(), &13);
    *selected.get_mut() += 4;
    assert_eq!(selected.get(), &17);
    assert_eq!(selected.remove(), 17);

    let retired = slab::Occupied::try_new(&mut table, second)
        .err()
        .expect("retired slot");
    let key = retired.value();
    assert_eq!(
        (key.index(), key.generation().nonzero()),
        (second.index(), actual.nonzero())
    );
    assert_eq!(
        retired.error().as_ref(),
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
        key::Handle::from_parts(key::Parts::new(index as u32, Generation::MIN))
    });
    for index in [2, 0, 5, 7, 1, 6, 4, 3] {
        let vacant = slab::raw::Vacant::at(&mut table, index);
        let vacant = vacant.expect("assertion failed: vacant.is_some()");
        let selected = vacant.stage(index).commit();
        assert!((selected.key()) == (keys[index as usize]));
        assert_eq!(*selected.get(), index);
    }
    assert!((table.len()) == (capacity::Count::new(8)));
    for index in [1, 6, 2, 5] {
        {
            let selected = (slab::Occupied::try_new(&mut table, keys[index]))
                .expect("slab key must retain its original slot observation");

            assert_eq!(selected.remove(), index as u32)
        }
    }
    assert!((table.len()) == (capacity::Count::new(4)));
    for index in [5, 2, 1, 6] {
        let old = keys[index];
        {
            let vacant = slab::raw::Vacant::at(&mut table, index as u32);
            let vacant = vacant.expect("assertion failed: vacant.is_some()");
            let selected = vacant.stage(index as u32).commit();
            keys[index] = selected.key();
        }
        let seen = Observation::Generation {
            actual: keys[index].generation(),
        };
        assert!(
            slab::Occupied::try_new(&mut table, old)
                .is_err_and(|error| error.into_parts() == (old, seen))
        );
    }
    for (index, key) in keys.into_iter().enumerate() {
        assert!(matches!(slab::Occupied::try_new(&mut table, key),
            Ok(entry) if *entry.get() == index as u32));
    }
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
        let vacant =
            slab::raw::Vacant::try_new(&mut table).expect("reservation returned after every rejection");
        let attempt = key::Handle::from_parts(key::Parts::new(index, actual));
        assert!(
            vacant
                .try_split(attempt)
                .is_err_and(|error| error.into_parts() == (attempt, expected))
        );
        assert!((table.len()) == (capacity::Count::new(1)));
    }
    let ((), counts) = Tracker::measure(|| {
        let vacant =
            slab::raw::Vacant::try_new(&mut table).expect("unissued reservation remains reusable");
        let (vacant, mut held) =
            (vacant.try_split(first)).expect("slab key must retain its original slot observation");

        let previous = held.get_mut();
        let mut inserted = vacant.stage(17).commit();
        assert_eq!(inserted.key().index(), 1);
        assert!((inserted.key().generation()) == (Generation::MIN));
        *inserted.get_mut() = 23;
        *previous = 19;
        assert_eq!(held.remove(), 19);
        let (vacant, value) = inserted.take();
        let restored = vacant.occupy(value + 1);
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
    let vacant = (slab::raw::Vacant::try_new(&mut table)).expect("other physical slot");
    let actual = last.generation();
    assert!(
        vacant
            .try_split(first)
            .is_err_and(|error| error.into_parts() == (first, Observation::Generation { actual }))
    );
    assert_eq!(table.remove(last), Some(13));
    let vacant =
        slab::raw::Vacant::try_new(&mut table).expect("rejected split returned the reservation");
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
    let storage = shared::Storage::<usize, Generation<{ u8::MAX as u32 }>>::try_new(
        capacity::Count::new(1),
    )
    .expect("shared storage allocation");
    let key = external::Key::new(0, Generation::<{ u8::MAX as u32 }>::MIN);
    assert!(matches!(
        storage.try_entry(key),
        Err(errors::Lookup::Physical { key: seen, cause: lookup::Error::Free { index: 0 } })
            if seen == key
    ));
    let key = external::Key::new(1, Generation::<{ u8::MAX as u32 }>::MIN);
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
    let mut table = external::Exclusive::<(), Generation, (), 2>::try_new(capacity::Count::new(5))
        .expect("odd partitioned extent");
    let mut finite =
        external::Exclusive::<(), Generation<3>, (), 2>::try_new(capacity::Count::new(2))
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
