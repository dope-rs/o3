pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell, ptr};

use common::{
    alloc::system::Tracker,
    depot::arena::{Borrowed, Failure, Resident},
};
use o3::depot::{
    arena::hash::{
        self, errors,
        runtime::{self, entry},
    },
    map,
};

#[test]
fn borrows_keep_shape() {
    let value = 7;
    let plan = (hash::Plan::new(4)).expect("the fixture capacity must fit");
    let mut store = runtime::Map::<Borrowed<'_>>::try_new(plan).expect("borrowed map");
    let key = store
        .try_vacant(7, |_| false)
        .map(|slot| slot.insert(Borrowed(&value)).key())
        .expect("borrowed resident");
    assert_eq!(store.get(key).map(|stored| *stored.0), Some(value));
}

#[test]
fn bounds_fit_u32() {
    if usize::BITS != 64 {
        return;
    }
    let limit = 1_usize << 30;
    let excess = limit + 1;

    hash::Plan::new(limit)
        .as_ref()
        .expect("required fixture outcome");
    let map = map::Plan::new(limit).expect("the shared index limit must fit");
    let (hash, counts) = Tracker::measure(|| hash::Plan::try_from(map));
    assert!((hash.expect("the resident layout must fit").capacity()) == (map.capacity()));
    assert_eq!(counts, [0; 4]);
    let expected = map::Plan::new(excess).err().expect("domain rejection");
    assert_eq!(expected.requested(), excess);
    assert!(
        matches!(hash::Plan::new(excess), Err(map::Capacity::Domain(error)) if error == expected)
    );
}

#[test]
fn allocations_are_exact() {
    let shape = map::Plan::fixed::<64>();
    let plan = hash::Plan::try_from(shape).expect("the shared plan must fit the resident layout");
    let ((), counts) = Tracker::measure(|| {
        let mut map =
            runtime::Map::<u64>::try_new(plan).expect("the sixty-four-resident map must allocate");
        let ((), hot) = Tracker::measure(|| {
            let mut keys = [None; 64];
            for value in 0..64_u64 {
                let key = map
                    .try_vacant(value & 7, |stored| *stored == value)
                    .map(|slot| slot.insert(value).key())
                    .expect("remaining resident slot");
                keys[value as usize] = Some(key);
            }
            for value in 0..64_u64 {
                let key =
                    (keys[value as usize]).expect("every inserted resident must retain its key");
                assert_eq!(map.get(key), Some(&value));
                assert!(
                    (map::raw::Query::find(&map, value & 7, |stored| *stored == value))
                        == (Some(key))
                );
            }
            for key in keys.into_iter().flatten() {
                assert!(map.entry(key).ok().map(entry::Live::remove).is_some());
            }
        });
        assert_eq!(hot, [0; 4]);
    });
    assert_eq!((counts[0], counts[2]), (1, 1));
    assert!(counts[1] >= 64 * std::mem::size_of::<u64>());
    assert_eq!(counts[1], counts[3]);
}

#[test]
fn fullness_tracks_reuse() {
    for capacity in [0, 1, 4] {
        let plan = (hash::Plan::new(capacity)).expect("fixture capacity must fit");
        let mut store = runtime::Map::<usize>::try_new(plan).expect("map");
        let ((), hot) = Tracker::measure(|| {
            let mut first = None;
            for value in 0..capacity {
                let key = store
                    .try_vacant(value as u64, |stored| *stored == value)
                    .map(|slot| slot.insert(value).key())
                    .expect("remaining slot");
                if value == 0 {
                    first = Some(key);
                }
            }
            assert!(
                matches!(store.try_vacant(99, |_| false).map(|slot| slot.insert(99).key()),
                Err(errors::Create::Full { capacity: actual }) if actual == capacity)
            );
            if let Some(first) = first {
                assert_eq!(store.entry(first).ok().map(entry::Live::remove), Some(0));
                let next = store
                    .try_vacant(7, |stored| *stored == 7)
                    .map(|slot| slot.insert(7).key())
                    .expect("reusable slot");
                assert_eq!(next.index(), first.index());
                assert!((next.generation()) != (first.generation()));
                assert!(store.get(first).is_none());
                assert_eq!(store.get(next), Some(&7));
                assert_eq!(store.len(), capacity);
                assert_eq!(store.values().count(), capacity);
            }
        });
        assert_eq!(hot, [0; 4]);
    }
}

#[test]
fn stops_before_mutation() {
    let plan = hash::Plan::new(3).expect("three-resident plan");
    let mut store = runtime::Map::<u64>::try_new(plan).expect("allocate resident map");
    let first = store
        .try_vacant(15, |stored| *stored == 7)
        .map(|slot| slot.insert(7).key())
        .expect("first resident");
    store
        .try_vacant(15, |stored| *stored == 9)
        .map(|slot| slot.insert(9).key())
        .expect("second resident");
    let ((), counts) = Tracker::measure(|| {
        let calls = cell::Cell::new(0);
        let error = map::raw::Query::try_find(&store, 15, |stored| {
            calls.set(calls.get() + 1);
            Err(Failure {
                code: 31,
                observed: *stored,
            })
        });
        assert!(matches!(
            error,
            Err(Failure {
                code: 31,
                observed: 7
            })
        ));
        assert_eq!(calls.get(), 1);
        let error = store.try_entry(15, |stored| {
            Err(Failure {
                code: 41,
                observed: *stored,
            })
        });
        assert!(matches!(
            error,
            Err(Failure {
                code: 41,
                observed: 7
            })
        ));
        assert_eq!(store.len(), 2);
        assert_eq!(store.get(first), Some(&7));
        let slot = match store
            .try_entry(15, |stored| Ok::<_, Failure>(*stored == 11))
            .expect("successful comparison")
        {
            map::Entry::Vacant(slot) => slot,
            map::Entry::Occupied(_) => None,
        }
        .expect("remaining resident slot");
        let key = slot.insert(11).key();
        assert_eq!(store.get(key), Some(&11));
        assert_eq!(store.len(), 3);
        assert!(matches!(
            store.try_entry(15, |stored| Ok::<_, Failure>(*stored == 13)),
            Ok(map::Entry::Vacant(None))
        ));
        assert!(
            matches!(store.try_entry(15, |stored| Ok::<_, Failure>(*stored == 11)), Ok(map::Entry::Occupied(entry)) if entry.key() == key)
        );
    });
    assert_eq!(counts, [0; 4]);
}

#[test]
fn preserves_spare() {
    let plan = hash::Plan::new(1).expect("one-resident plan");
    let mut store = runtime::Map::<u64>::try_new(plan).expect("allocate resident map");
    let index = match store.try_entry(3, |stored| Ok::<_, Failure>(*stored == 17)) {
        Ok(map::Entry::Vacant(Some(slot))) => Some(slot.index()),
        _ => None,
    }
    .expect("the empty map must reserve a slot");
    assert_eq!(store.len(), 0);
    let key = store
        .try_vacant(3, |stored| *stored == 17)
        .map(|slot| slot.insert(17).key())
        .expect("the dropped vacancy must leave its slot available");
    assert_eq!(key.index(), index.raw());
}

#[test]
fn staging_retains_identity() {
    let drops = cell::Cell::new(0);
    let ((), counts) = Tracker::measure(|| {
        let mut store =
            runtime::Map::<Resident<'_>, (), ()>::try_new(hash::Plan::new(2).expect("capacity"))
                .expect("resident allocation");
        let first = store
            .vacant()
            .expect("first slot")
            .insert(Resident {
                name: "",
                drops: &drops,
            })
            .key();
        let second = store
            .vacant()
            .expect("second slot")
            .insert(Resident {
                name: "",
                drops: &drops,
            })
            .key();
        let pointer = ptr::from_ref(store.get(first).expect("pending resident"));
        {
            let entry::Phase::Staged(staged) = store.entry(first).expect("pending").into_phase()
            else {
                panic!("pending indexed");
            };
            let _spare = staged
                .try_reserve(7, "a")
                .map_err(|(_, key)| key)
                .expect("vacant tag");
        }
        assert!(map::raw::Query::find(&store, 7, |value| value.name == "a").is_none());
        {
            let staged = store.entry(first).expect("pending").unindex();
            let mut reserved = staged
                .try_reserve(7, "a")
                .map_err(|(_, key)| key)
                .expect("vacant tag");
            reserved.get_mut().name = "a";
            assert!(reserved.commit().key() == first);
        }
        {
            let staged = store.entry(second).expect("pending").unindex();
            let (staged, clash) = staged.try_reserve(7, "a").err().expect("collision");
            assert!(staged.key() == second && clash == first);
        }
        assert!(
            store
                .find(7, |value| value.name == "a")
                .expect("indexed")
                .unindex()
                .key()
                == first
        );
        assert!(store.vacant().is_none());
        assert_eq!(
            ptr::from_ref(store.get(first).expect("retiring resident")),
            pointer
        );
        assert_eq!(drops.get(), 0);
        {
            let staged = store.entry(second).expect("pending").unindex();
            let mut reserved = staged
                .try_reserve(7, "a")
                .map_err(|(_, key)| key)
                .expect("retired tag");
            reserved.get_mut().name = "a";
            reserved.commit();
        }
        store.entry(first).expect("retiring").discard();
        assert_eq!(drops.get(), 1);
        let next = store
            .vacant()
            .expect("released slot")
            .insert(Resident {
                name: "",
                drops: &drops,
            })
            .key();
        assert_eq!(next.index(), first.index());
        assert!(next.generation() != first.generation());
        assert!(store.get(first).is_none());
        assert!(matches!(
            store.entry(next).expect("new generation").into_phase(),
            entry::Phase::Staged(_)
        ));
        assert!(map::raw::Query::find(&store, 7, |value| value.name == "a") == Some(second));
    });
    assert_eq!(drops.get(), 3);
    assert_eq!((counts[0], counts[2]), (1, 1));
    assert_eq!(counts[1], counts[3]);
}
