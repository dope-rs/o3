pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{array, cell, collections::BTreeMap, ptr, rc::Rc};

use common::{
    Order,
    alloc::system::Tracker,
    depot::{arena::Item, model::Random},
};
use o3::depot::{
    arena::{
        hash::{
            self, errors,
            runtime::{self, entry},
        },
        slab::key,
    },
    map,
};

#[test]
fn drops_live_reverse_dense() {
    let drops = cell::Cell::new(Some(0));
    let mut map =
        runtime::Map::<Order<'_>>::try_new(hash::Plan::new(4).expect("capacity")).expect("map");
    let keys: [_; 4] = array::from_fn(|index| {
        map.try_vacant(0, |_| false)
            .map(|slot| slot.insert(Order(&drops, index as u64 + 1)).key())
            .expect("vacancy")
    });
    drop(
        map.entry(keys[1])
            .ok()
            .map(entry::Live::remove)
            .expect("live"),
    );
    drop(map);
    assert_eq!(drops.get(), Some(2341));
}

#[test]
fn matcher_keeps_failure() {
    let plan = hash::Plan::new(2).expect("capacity");
    let mut map = runtime::Map::<u32>::try_new(plan).expect("map");
    let key = map
        .try_vacant(9, |_| false)
        .map(|slot| slot.insert(7).key())
        .expect("resident");
    let life = Rc::new(());
    let token = String::from("matcher");
    let mark = &token;
    let held = Rc::clone(&life);
    let error = map::raw::Query::try_find(&map, 9, move |value| {
        assert_eq!(Rc::strong_count(&held), 2);
        Err::<bool, _>((*value, mark))
    });
    assert!(matches!(error, Err((7, observed)) if ptr::eq(observed, mark)));
    assert_eq!(Rc::strong_count(&life), 1);

    let held = Rc::clone(&life);
    let error = map.try_entry(9, move |value| {
        assert_eq!(Rc::strong_count(&held), 2);
        Err::<bool, _>((*value, mark))
    });
    assert!(matches!(error, Err((7, observed)) if ptr::eq(observed, mark)));
    assert_eq!(Rc::strong_count(&life), 1);
    assert_eq!(map.len(), 1);
    assert_eq!(map.get(key), Some(&7));

    for value in [7, 8] {
        let held = Rc::clone(&life);
        let found = map::raw::Query::try_find(&map, 9, move |stored| {
            assert_eq!(Rc::strong_count(&held), 2);
            Ok::<_, ()>(*stored == value)
        })
        .expect("lookup");
        assert!(found == (value == 7).then_some(key));
        assert_eq!(Rc::strong_count(&life), 1);
    }

    let held = Rc::clone(&life);
    let created = map
        .try_vacant(9, move |_| {
            assert_eq!(Rc::strong_count(&held), 2);
            false
        })
        .map(|slot| {
            slot.insert({
                assert_eq!(Rc::strong_count(&life), 1);
                8
            })
            .key()
        })
        .expect("created");
    assert_eq!(map.get(created), Some(&8));
}

#[test]
fn rejects_unproved_keys() {
    let plan = (hash::Plan::new(1)).expect("capacity must fit");
    let mut map = (runtime::Map::<u64>::try_new(plan)).expect("map must allocate");
    let first = map
        .try_vacant(3, |stored| *stored == 3)
        .map(|slot| slot.insert(3).key())
        .expect("hash key must own its original vacant slot");
    assert!(map.key_value_at(first.index() as usize) == Some((first, &3)));
    assert!(map.key_at(map.capacity()).is_none());

    let outside =
        key::Handle::<runtime::Domain>::from_parts(key::Parts::new(7, first.generation()));
    assert!(
        matches!(map.entry(outside), Err(errors::Lookup::Index { key, capacity: 1 }) if key == outside)
    );
    let selected = (map.entry(first)).expect("hash key must retain its original generation");

    assert_eq!(selected.remove(), 3);
    assert!(map.get(first).is_none());
    assert!(map.key_value_at(first.index() as usize).is_none());
    assert!(
        matches!(map.entry(first), Err(errors::Lookup::Vacant { key, actual }) if key == first && Some(actual) == first.generation().checked_add(1))
    );
    let second = (map
        .try_vacant(5, |value| *value == 5)
        .map(|slot| slot.insert(5).key()))
    .expect("hash key must own its original vacant slot");
    assert!(map.key_at(second.index() as usize) == Some(second));

    assert_eq!(second.index(), first.index());
    assert!(
        matches!(map.entry(first), Err(errors::Lookup::Generation { key, actual }) if key == first && actual == second.generation())
    );
    let (selected, delta) = Tracker::measure(|| map.entry(second));
    assert_eq!(delta, [0; 4]);
    let mut selected = (selected).expect("hash key must retain its original generation");

    *selected.get_mut() += 2;
    assert_eq!(*selected.get(), 7);
    selected.discard();
    assert_eq!(map.len(), 0);
    assert!((map::raw::Query::find(&map, 5, |_| true)).is_none());
}

#[test]
fn rejects_before_create() {
    let plan = hash::Plan::new(1).expect("capacity");
    let mut map = runtime::Map::<u64>::try_new(plan).expect("map");
    let vacant = map.try_vacant(3, |value| *value == 3).expect("vacancy");
    assert_eq!(vacant.index().raw(), 0);
    let mut live = vacant.insert(3);
    *live.get_mut() += 4;
    assert_eq!(*live.get(), 7);
    *live.get_mut() = 3;
    let first = live.key();
    let (clash, delta) = Tracker::measure(|| map.try_vacant(3, |value| *value == 3));
    assert!(matches!(clash, Err(errors::Create::Occupied { key }) if key == first));
    assert_eq!(delta, [0; 4]);
    let (full, delta) = Tracker::measure(|| map.try_vacant(5, |value| *value == 5));
    assert!(matches!(full, Err(errors::Create::Full { capacity: 1 })));
    assert_eq!(delta, [0; 4]);
    assert_eq!(map.len(), 1);
    assert_eq!(map.get(first), Some(&3));
    assert!(map::raw::Query::find(&map, 3, |value| *value == 3) == Some(first));
}

#[test]
fn randomized_model_matches() {
    const CAPACITY: usize = 17;
    const DOMAIN: u8 = 31;
    let plan = (hash::Plan::new(CAPACITY)).expect("the fixture capacity must fit");
    let mut map = (runtime::Map::<Item>::try_new(plan))
        .expect("the seventeen-resident model map must allocate");
    let mut model = BTreeMap::new();
    let mut keys = [None; DOMAIN as usize];
    let mut ptrs = [None; DOMAIN as usize];
    let mut stale = Vec::new();
    let mut rng = Random::<u64, 13, 7, 17>::try_new(0x6a09_e667_f3bc_c909_u64).expect("shifts");

    for step in 0..100_000_u64 {
        let random = rng.advance();
        let op = random % 5;
        let random = rng.advance();
        let id = (random % u64::from(DOMAIN)) as u8;
        match op {
            0 | 1 => {
                let inserted = map
                    .try_vacant(Item::hash(id), |stored| stored.id == id)
                    .map(|slot| slot.insert(Item { id, revision: step }).key());
                if model.contains_key(&id) {
                    assert!(matches!(inserted, Err(errors::Create::Occupied { key })
                        if Some(key) == keys[id as usize]));
                } else if model.len() == CAPACITY {
                    assert!(matches!(
                        inserted,
                        Err(errors::Create::Full { capacity: CAPACITY })
                    ));
                } else {
                    assert!(inserted.is_ok());
                    if let Ok(key) = inserted {
                        model.insert(id, step);
                        keys[id as usize] = Some(key);
                        ptrs[id as usize] =
                            Some(map.get(key).expect("inserted model resident") as *const Item);
                    }
                }
            }
            2 => {
                if let Some(key) = keys[id as usize].take() {
                    let gone = map
                        .entry(key)
                        .ok()
                        .map(entry::Live::remove)
                        .expect("model resident removal");
                    assert_eq!(model.remove(&id), Some(gone.revision));
                    ptrs[id as usize] = None;
                    stale.push(key);
                }
            }
            3 => {
                assert!(
                    (map::raw::Query::find(&map, Item::hash(id), |stored| stored.id == id))
                        == (keys[id as usize])
                )
            }
            _ => {
                if let Some(key) = keys[id as usize] {
                    map.get_mut(key).expect("mutable model resident").revision = step;
                    model.insert(id, step);
                }
            }
        }
        assert_eq!(map.len(), model.len());
        for (&id, &revision) in &model {
            let key = keys[id as usize].expect("live model key");
            let item = map.get(key).expect("live model resident");
            assert_eq!((item.id, item.revision), (id, revision));
            assert_eq!(
                item as *const Item,
                ptrs[id as usize].expect("live resident address")
            );
        }
        for key in stale.iter().rev().take(8) {
            assert!(map.get(*key).is_none());
        }
    }
}

#[test]
fn projects_neighbors() {
    let mut map =
        runtime::Map::<u64>::try_new(hash::Plan::new(2).expect("two slots")).expect("map");
    let first = map
        .try_vacant(11, |_| false)
        .expect("first vacancy")
        .insert(11);
    let first_id = first.key();
    let first_at = first.slot_index();
    let second = map
        .try_vacant(29, |_| false)
        .expect("second vacancy")
        .insert(29);
    let next_id = second.key();
    let next_at = second.slot_index();
    let (removed, allocs) = Tracker::measure(|| {
        // SAFETY: both original rows remain live and indexed in this map.
        let mut selected = unsafe { hash::raw::Core::bind(&mut map, first_at) };
        let neighbor = unsafe { hash::raw::Core::project(&selected, next_at) };
        assert_eq!(selected.key(), first_id);
        assert_eq!(selected.as_ptr(), ptr::from_mut(selected.get_mut()));
        assert_eq!(unsafe { *neighbor }, 29);
        *selected.get_mut() += 12;
        selected.remove()
    });
    assert_eq!(allocs, [0; 4]);
    assert_eq!(removed, 23);
    assert_eq!(map.get(next_id), Some(&29));
    assert!(map.get(first_id).is_none());
}
