pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, mem, rc::Rc};

use common::{
    alloc::system::Tracker,
    depot::{
        map::{Aligned, Model, Query, Row, Select, Visits},
        model::{Random, drops::Tracked},
    },
};
use o3::{
    alloc::{self, array},
    depot::{
        capacity::{Count, Full},
        map::{
            Entry, Plan,
            keyed::{Fixed, Ranked, inline, linked, pool::Owner as _},
        },
    },
};

type Priority<K, P, V> = linked::Table<Ranked<K, P, V>, Box<[Option<linked::Link>]>>;
type Table<V> = inline::Table<Row<V>, Box<[Option<Row<V>>]>>;

#[test]
fn keeps_element_bounds() {
    let limit = 1_usize << 30;
    let plan = Plan::new(limit).expect("inclusive upper bound");
    assert_eq!(plan.capacity().get(), limit);
    for excess in [limit + 1, usize::MAX] {
        assert_eq!(
            Plan::new(excess).err().expect("outside domain").requested(),
            excess
        );
    }
    type Bucket = Option<Row<[u8; 1 << (usize::BITS / 2 + 2)]>>;
    let (rows, counts) = Tracker::activity(|| {
        array::raw::Block::<mem::MaybeUninit<Bucket>, usize>::try_new(plan.buckets(), ())
    });
    assert!(matches!(rows, Err(alloc::Error::Overflow)));
    counts.assert_idle();
    let table = Tracker::fail_after(0, || Table::<u64>::try_new(plan));
    assert!(matches!(table, Err(alloc::Error::Exhausted)));
}

#[test]
fn allocations_are_exact() {
    let shape = Plan::fixed::<64>();
    let (freed, bytes) = {
        let (map, alloc) = Tracker::measure(|| Table::try_new(shape));
        let mut map = map.expect("table");
        let [allocs, bytes, frees, freed] = alloc;
        assert_eq!((allocs, frees, freed), (1, 0, 0));
        assert_eq!(bytes, shape.buckets() * size_of::<Option<Row<u64>>>());
        Tracker::assert_idle(|| {
            for key in 0..64_u64 {
                map.entry(Query(key & 7, key))
                    .expect("capacity")
                    .vacant()
                    .expect("unused")
                    .insert(key);
            }
            for key in 0..64_u64 {
                assert_eq!(map.get(Query(key & 7, key)).map(|r| &r.value), Some(&key));
            }
            for key in 0..64_u64 {
                assert_eq!(map.remove(Query(key & 7, key)).map(|r| r.value), Some(key));
            }
        });
        (Tracker::begin(), bytes)
    };
    freed.assert_freed(1, bytes);
}

#[test]
fn fixed_bound() {
    type Map<const N: usize> = inline::Table<Row<u64>, Fixed<Option<Row<u64>>, N, true>>;
    let bytes = size_of::<Option<Row<u64>>>();
    let ((), empty) = Tracker::measure(|| {
        let mut map = Map::<0>::try_fixed().expect("empty table");
        assert_eq!(map.limit(), 0);
        assert!(matches!(map.entry(Query(7, 0)), Err(Full)));
    });
    assert_eq!(empty, [1, bytes, 1, bytes]);
    let ((), counts) = Tracker::measure(|| {
        let mut map = Map::<3>::try_fixed().expect("three items");
        assert_eq!(map.limit(), 3);
        for key in 0..3 {
            let Ok(Entry::Vacant(place)) = map.entry(Query(7, key)) else {
                unreachable!("vacant")
            };
            place.insert(key);
        }
        assert!(matches!(map.entry(Query(7, 2)), Ok(Entry::Occupied(_))));
        assert!(matches!(map.entry(Query(7, 3)), Err(Full)));
        assert_eq!(map.remove(Query(7, 0)).map(|row| row.value), Some(0));
        assert_eq!(map.get(Query(7, 2)).map(|row| row.value), Some(2));
        let Ok(Entry::Vacant(place)) = map.entry(Query(7, 3)) else {
            unreachable!("vacant")
        };
        place.insert(3);
        assert_eq!(map.len(), 3);
    });
    assert_eq!(counts, [1, 8 * bytes, 1, 8 * bytes]);
}

#[test]
fn fingerprints_remain() {
    let mut map = Table::try_new(Plan::fixed::<2>()).expect("table");
    let compared = Cell::new(0);
    assert!(map.get(Visits(&compared)).is_none());
    assert_eq!(compared.get(), 0);
    for query in [Query(u64::MAX, 1), Query(0, 2)] {
        map.entry(query)
            .expect("capacity")
            .vacant()
            .expect("vacant")
            .insert(query.1);
    }
    assert_eq!(map.get(Query(u64::MAX, 1)).map(|r| &r.value), Some(&1));
    assert_eq!(map.remove(Query(u64::MAX, 1)).map(|r| r.value), Some(1));
    assert_eq!(map.get(Query(0, 2)).map(|r| &r.value), Some(&2));
}

#[test]
fn retains_flat_admission() {
    let mut table = Table::try_new(Plan::fixed::<2>()).expect("table");
    for value in [1, 1, 2] {
        match table.entry(Query(7, value)).expect("room") {
            Entry::Occupied(entry) => assert_eq!(entry.get().value, value),
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
        }
    }
    assert_eq!(table.remove(Query(7, 1)).map(|r| r.value), Some(1));
    let held = String::from("held");
    let entry = table
        .entry(Query(7, 3))
        .expect("room")
        .vacant()
        .expect("free");
    let value = entry.insert(3).detach();
    assert_eq!((value.value, held.as_str()), (3, "held"));
    assert_eq!(table.len(), 2);
    let entry = table.occupied(Query(7, 2)).expect("member");
    assert_eq!((entry.into_inner().value, held.as_str()), (2, "held"));
    assert_eq!(table.remove(Query(7, 3)).map(|r| r.value), Some(3));
}

#[test]
fn binds_probe_to_mutation() {
    let mut table = Table::try_new(Plan::fixed::<1>()).expect("table");
    let query = Query(7, 1);
    table
        .entry(query)
        .expect("room")
        .vacant()
        .expect("free")
        .insert(String::from("value"));
    let other = String::from("duplicate");
    assert!(
        matches!(table.entry(query),Ok(Entry::Occupied(entry)) if entry.get().value=="value" && other=="duplicate")
    );
    table
        .occupied(query)
        .expect("inserted")
        .detach()
        .value
        .push_str(" probed");
    assert!(matches!(table.entry(Query(9, 1)), Err(Full)));
    table
        .get_mut(query)
        .expect("inserted")
        .value
        .push_str(" direct");
    let mut entry = table.occupied(query).expect("inserted");
    entry.get_mut().value.push_str(" updated");
    assert_eq!(entry.get().value, "value probed direct updated");
    assert_eq!(entry.into_inner().value, "value probed direct updated");
    assert_eq!(table.values().count(), 0);
    table
        .entry(Query(11, 1))
        .expect("room")
        .vacant()
        .expect("restored")
        .insert(String::from("reused"));
    assert_eq!(
        table.get(Query(11, 1)).map(|r| r.value.as_str()),
        Some("reused")
    );
    assert_eq!(
        table.values().map(|r| r.value.as_str()).collect::<Vec<_>>(),
        ["reused"]
    );
}

#[test]
fn reuses_wrapped_clusters() {
    let plan = Plan::fixed::<8>();
    assert!(plan.capacity() == Count::new(8));
    let mut table = Table::try_new(plan).expect("capacity");
    for epoch in 0..256u32 {
        for key in 0..8u32 {
            let place = table
                .entry(Query(15, key.into()))
                .expect("room")
                .vacant()
                .expect("vacant");
            assert_eq!(place.insert((epoch, key)).get().value, (epoch, key));
        }
        if epoch % 2 == 0 {
            table.clear();
        } else {
            for key in [3u32, 0, 7, 1, 6, 2, 5, 4] {
                assert_eq!(
                    table.remove(Query(15, key.into())).map(|r| r.value),
                    Some((epoch, key))
                );
            }
        }
        assert_eq!(table.values().count(), 0);
    }
}

#[test]
fn matcher_releases_capture() {
    let mut table = Table::try_new(Plan::fixed::<1>()).expect("table");
    let life = Rc::new(());
    let query = Query(7, 11);
    table
        .entry(query)
        .expect("room")
        .vacant()
        .expect("vacant")
        .insert((11, Rc::clone(&life)));
    assert_eq!(Rc::strong_count(&life), 2);
    for matches in [true, false] {
        let key = Query(7, if matches { 11 } else { 12 });
        let rejected = Rc::clone(&life);
        assert_eq!(Rc::strong_count(&life), 3);
        match table.entry(key) {
            Ok(Entry::Occupied(entry)) => assert!(matches && entry.get().value.0 == 11),
            Err(Full) => assert!(!matches),
            Ok(Entry::Vacant(_)) => panic!("full"),
        }
        drop(rejected);
        assert_eq!(Rc::strong_count(&life), 2);
        assert_eq!(table.get(key).map(|r| &r.value.0), matches.then_some(&11));
        assert_eq!(Rc::strong_count(&life), 2);
    }
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(query).map(|r| &r.value.0), Some(&11));
    drop(table);
    assert_eq!(Rc::strong_count(&life), 1);
}

#[test]
fn clear_restores_table() {
    let drops = [Cell::new(Some(0)), Cell::new(Some(0)), Cell::new(Some(0))];
    {
        let plan = Plan::fixed::<2>();
        let mut table = (Table::<Tracked<'_>>::try_new(plan))
            .expect("the two-slot clearable flat table must allocate");
        for index in 0..2 {
            let value = Tracked::try_new(index, &drops).expect("drop counter exists");
            table
                .entry(Query(u64::from(index), 0))
                .expect("room")
                .vacant()
                .expect("available slot")
                .insert(value);
        }
        table.clear();
        table.clear();
        assert_eq!(table.values().count(), 0);
        assert_eq!(drops.each_ref().map(Cell::get), [1, 1, 0].map(Some));
        let value = Tracked::try_new(2, &drops).expect("drop counter exists");
        table
            .entry(Query(2, 0))
            .expect("room")
            .vacant()
            .expect("cleared slot")
            .insert(value);
        assert_eq!(table.values().count(), 1);
        assert!(table.get(Query(2, 0)).is_some());
        assert_eq!(drops.each_ref().map(Cell::get), [1, 1, 0].map(Some));
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 3]);
}

#[test]
fn priority_drops_values() {
    let drops = [Cell::new(Some(0)), Cell::new(Some(0))];
    {
        let plan = Plan::new(2).expect("plan");
        let mut map = Priority::<u64, u64, _>::try_new(plan).expect("map");
        for key in 0_u64..2 {
            let value = Tracked::try_new(key as u8, &drops).expect("counter");
            let Entry::Vacant(entry) = map.entry(Query::collision(key)).expect("capacity") else {
                panic!("occupied");
            };
            entry.insert((key, value));
        }
        drop(
            map.occupied(Query::collision(0))
                .map(|e| e.into_inner().into_parts().2)
                .expect("member"),
        );
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}

#[test]
fn moves_only_indices() {
    let result = Plan::new(4);
    let plan = result.expect("four entries must fit the priority-map storage layout");
    let (result, counts) = Tracker::measure(|| Priority::<u64, u64, u64>::try_new(plan));
    let mut map = result.expect("the four-entry priority map must allocate");
    assert_eq!(counts[0], 3);
    assert_eq!(mem::size_of_val(&map), 56);

    Tracker::assert_idle(|| {
        for (key, rank, value) in [(10, 30, 100), (20, 20, 200)] {
            let Entry::Vacant(entry) = map.entry(Query::collision(key)).expect("capacity") else {
                panic!("occupied");
            };
            entry.insert((rank, value));
        }
        let address = (map
            .occupied(Query::collision(10))
            .map(|entry| entry.get().value() as *const _))
        .expect("inserted priority value");
        let mut entry =
            (map.occupied(Query::collision(10))).expect("inserted priority key must be occupied");
        *entry.get_mut().value_mut() += 1;
        assert_eq!(entry.get().rank(), &30);
        entry.set(5);
        assert_eq!(entry.get().rank(), &5);
        let Entry::Vacant(entry) = map.entry(Query::collision(40)).expect("capacity") else {
            panic!("occupied");
        };
        entry.insert((40, 400));
        assert_eq!(
            map.occupied(Query::collision(10))
                .map(|entry| entry.get().value() as *const _),
            Some(address)
        );
        assert_eq!(map.pool().len(), 3);
        assert_eq!(
            map.peek().map(|e| (e.key(), e.rank(), e.value())),
            Some((&10, &5, &101))
        );
        assert_eq!(
            map.peek_mut().map(|e| e.into_inner().into_parts()),
            Some((10, 5, 101))
        );
        assert_eq!(
            map.occupied(Query::collision(20))
                .map(|e| e.into_inner().into_parts().2),
            Some(200)
        );
        assert_eq!(
            map.peek_mut().map(|e| e.into_inner().into_parts()),
            Some((40, 40, 400))
        );
    });
}

#[test]
fn keeps_high_alignment() {
    const CAPACITY: usize = 3;
    const BYTES: usize = 4 * 320 + 3 * 4 + 8 * 12;

    assert_eq!(mem::size_of::<Plan>(), mem::size_of::<u32>());
    let result = Plan::new(CAPACITY);
    let plan = result.expect("three aligned entries must fit the priority-map storage layout");
    let (result, counts) =
        Tracker::measure(|| Priority::<Aligned, Aligned, Aligned>::try_new(plan));
    let mut map = result.expect("the aligned three-entry map must allocate");
    assert_eq!(counts, [3, BYTES, 0, 0]);
    let Ok(Entry::Vacant(entry)) = map.entry(Query::collision(Aligned(11))) else {
        panic!("vacant");
    };
    entry.insert((Aligned(7), Aligned(13)));
    let (key, priority, value) = map
        .peek()
        .map(|e| (e.key(), e.rank(), e.value()))
        .expect("inserted priority entry");
    assert_eq!((key.0, priority.0, value.0), (11, 7, 13));
    assert_eq!((key as *const Aligned).addr() % 64, 0);
    assert_eq!((priority as *const Aligned).addr() % 64, 0);
    assert_eq!((value as *const Aligned).addr() % 64, 0);

    let ((), release) = Tracker::measure(|| drop(map));
    assert_eq!(release, [0, 0, 3, BYTES]);
}

#[test]
fn matches_collision_churn() {
    const CAPACITY: usize = 23;
    const STEPS: usize = 50_000;

    let result = Plan::new(CAPACITY);
    let plan = result.expect("churn capacity must fit the priority-map storage layout");
    let result = Priority::<u64, (u64, u64), u64>::try_new(plan);
    let mut map = result.expect("the 23-entry collision map must allocate");
    let mut model = Vec::<Model>::with_capacity(CAPACITY);
    let mut rng = Random::<u64, 7, 9, 8>::try_new(0xa076_1d64_78bd_642f_u64).expect("shifts");

    for step in 0..STEPS {
        let random = rng.advance();
        let key = random.rotate_left(23) % 53;
        match random % 5 {
            0 => {
                let value = step as u64;
                let priority = (random, value);
                let found = model.iter().any(|entry| entry.key == key);
                let probe = Query::collision(key);
                match map.entry(probe) {
                    Ok(Entry::Occupied(entry)) => {
                        assert!(found);
                        assert_eq!(*entry.get().key(), key);
                    }
                    Err(rejected) => {
                        assert!(!found);
                        assert_eq!(model.len(), CAPACITY);
                        assert_eq!((probe.key, rejected), (key, Full));
                        assert!(map.occupied(probe).is_none());
                    }
                    Ok(Entry::Vacant(entry)) => {
                        assert!(!found);
                        assert!(model.len() < CAPACITY);
                        entry.insert((priority, value));
                        model.push(Model {
                            key,
                            value,
                            priority,
                        });
                    }
                }
            }
            1 => {
                let expected = model
                    .iter()
                    .position(|entry| entry.key == key)
                    .map(|index| model.swap_remove(index).value);
                assert_eq!(
                    map.occupied(Query::collision(key))
                        .map(|e| e.into_inner().into_parts().2),
                    expected
                );
            }
            2 => {
                let expected = model
                    .iter_mut()
                    .find(|entry| entry.key == key)
                    .map(|entry| {
                        let next = (random.rotate_left(11), step as u64);
                        mem::replace(&mut entry.priority, next)
                    });
                let occupied = map
                    .entry(Query::collision(key))
                    .ok()
                    .and_then(Select::occupied);
                if let Some(expected) = expected {
                    let mut entry = occupied
                        .expect("a key present in the churn model must be occupied in the map");
                    let next = (random.rotate_left(11), step as u64);
                    assert_eq!(entry.get().rank(), &expected);
                    entry.set(next);
                } else {
                    assert!(occupied.is_none());
                }
            }
            3 => {
                let index = model
                    .iter()
                    .enumerate()
                    .min_by_key(|entry| entry.1.priority)
                    .map(|entry| entry.0);
                let expected = index.map(|index| model.swap_remove(index));
                assert_eq!(
                    map.peek_mut().map(|e| e.into_inner().into_parts()),
                    expected.map(|entry| (entry.key, entry.priority, entry.value))
                );
            }
            _ => assert_eq!(
                map.occupied(Query::collision(key))
                    .map(|entry| *entry.get().value()),
                model
                    .iter()
                    .find_map(|entry| (entry.key == key).then_some(entry.value))
            ),
        }
        assert_eq!(map.pool().len(), model.len());
        assert_eq!(
            map.peek().map(|entry| entry.rank()),
            model.iter().map(|entry| &entry.priority).min()
        );
    }
}

#[test]
fn packs_small_planes() {
    let plan = (Plan::new(3)).expect("three small entries must fit");
    let (built, cold) = Tracker::measure(|| Priority::<u32, u32, u32>::try_new(plan));
    assert_eq!(cold, [3, 188, 0, 0]);
    let freed = {
        let mut map = (built).expect("the measured priority map must allocate");
        Tracker::assert_idle(|| {
            for key in 1..=3 {
                let Entry::Vacant(entry) = map.entry(Query::collision(key)).expect("capacity")
                else {
                    panic!("occupied");
                };
                entry.insert((4 - key, key * 10));
            }
            assert_eq!(
                map.peek_mut().map(|e| e.into_inner().into_parts()),
                Some((3, 1, 30))
            );
            assert_eq!(
                map.occupied(Query::collision(1))
                    .map(|e| e.into_inner().into_parts().2),
                Some(10)
            );
            assert_eq!(
                map.peek_mut().map(|e| e.into_inner().into_parts()),
                Some((2, 2, 20))
            );
            assert_eq!(map.pool().len(), 0);
        });
        Tracker::begin()
    };
    freed.assert_freed(3, 188);
}

#[test]
fn alloc_empty_index() {
    use o3::depot::map::keyed::{inline::Table, linked::Link};

    for (capacity, buckets) in [(0, 1), (1, 2), (257, 1024), (65_537, 262_144)] {
        let plan = Plan::new(capacity).expect("capacity fits");
        let (built, counts) = Tracker::measure(|| Table::<Link, Box<[_]>>::try_new(plan));
        let table = built.expect("index allocates");
        assert_eq!(counts, [1, buckets * size_of::<Option<Link>>(), 0, 0]);
        assert_eq!(table.limit(), capacity);
        assert_eq!(table.len(), 0);
        assert_eq!(table.values().count(), 0);
    }
}
