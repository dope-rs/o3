pub mod common;

use core::iter;
use std::{array, cell::Cell, mem, ops::ControlFlow, ptr};

use common::{Counted, alloc::system::Tracker, depot::queue::group::Owned as _};
use o3::{
    base::cell::region,
    depot::{
        array::Index,
        capacity::Count,
        queue::group::{
            self, Ledger, capacity,
            drain::{Clear, Drain},
        },
    },
    mem::slot::Vacant,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn accepts_256_runs() {
    let lane = Index::<1>::at::<0>();
    let capacity = capacity::Count::try_from(256).expect("capacity");
    let mut ledger = Ledger::<usize, 1>::try_new(capacity).expect("ledger");
    group::Batch::<_, 1, 256>::new(&mut ledger)
        .expect("credits")
        .bind([(lane, 7); 256])
        .expect("owners")
        .insert(array::from_fn(|value| value), [[]; 256]);
    assert!(ledger.iter_owner(7, lane).copied().eq(0..256));
    for value in 0..256 {
        assert_eq!(ledger.pop_front(lane, 7), Some(value));
    }
    assert_eq!(ledger.available(), 256);
}

#[test]
fn drops_declined_once() {
    let drops = Cell::new(Some(0));
    let lane = Index::<1>::at::<0>();
    let capacity = capacity::Count::try_from(1).expect("capacity");
    let mut ledger = Ledger::<Counted<&Cell<Option<usize>>>, 1>::try_new(capacity).expect("ledger");
    let mut place = mem::MaybeUninit::uninit();
    let bound = group::Batch::<_, 1, 1>::new(&mut ledger)
        .expect("credit")
        .bind_in(Vacant::new(&mut place), [(lane, 11)])
        .expect("owner");
    region::Seed::scope(&mut (), |seed, ()| {
        let mut fill = mem::MaybeUninit::uninit();
        let runs = group::Fill::new_in(
            bound,
            Vacant::new(&mut fill),
            seed.token(),
            [((), Counted(&drops))],
            [[]],
        );
        let ControlFlow::Continue((((), value), seat)) = runs.next() else {
            panic!("one run");
        };
        let (place, lent) = seat.vacant();
        drop(lent.insert(place.insert(value)));
    });
    assert_eq!(
        (drops.get(), ledger.available(), ledger.lane_len(lane)),
        (Some(1), 1, 0)
    );
    assert!(ledger.get(11, lane).is_none());
    group::Batch::<_, 1, 1>::new(&mut ledger)
        .expect("refunded credit")
        .bind([(lane, 12)])
        .expect("refunded owner")
        .insert([Counted(&drops)], [[]]);
    drop(ledger);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn drops_partial_fill() {
    let drops = Cell::new(Some(0));
    let lane = Index::<1>::at::<0>();
    let capacity = capacity::Count::try_from(4).expect("capacity");
    let mut ledger = Ledger::<Counted<&Cell<Option<usize>>>, 1>::try_new(capacity).expect("ledger");
    let mut place = mem::MaybeUninit::uninit();
    let bound = group::Batch::<_, 1, 2, 1>::new(&mut ledger)
        .expect("credits")
        .bind_in(Vacant::new(&mut place), [(lane, 5), (lane, 6)])
        .expect("owners");
    region::Seed::scope(&mut (), |seed, ()| {
        let mut fill = mem::MaybeUninit::uninit();
        let runs = group::Fill::new_in(
            bound,
            Vacant::new(&mut fill),
            seed.token(),
            [((), Counted(&drops)), ((), Counted(&drops))],
            [[Counted(&drops)], [Counted(&drops)]],
        );
        let ControlFlow::Continue((((), head), seat)) = runs.next() else {
            panic!("first run");
        };
        let (place, lent) = seat.vacant();
        let ControlFlow::Continue((tail, seat)) = lent.insert(place.insert(head)).next() else {
            panic!("first tail");
        };
        assert_eq!(drops.get(), Some(0));
        drop(seat);
        assert_eq!(drops.get(), Some(3));
        drop(tail);
    });
    assert_eq!(
        (drops.get(), ledger.available(), ledger.lane_len(lane)),
        (Some(4), 4, 0)
    );
    assert!(ledger.get(5, lane).is_none() && ledger.get(6, lane).is_none());
}

#[test]
fn drops_held_place() {
    let drops = Cell::new(Some(0));
    let lane = Index::<1>::at::<0>();
    let capacity = capacity::Count::try_from(4).expect("capacity");
    let mut ledger = Ledger::<Counted<&Cell<Option<usize>>>, 1>::try_new(capacity).expect("ledger");
    let mut place = mem::MaybeUninit::uninit();
    let bound = group::Batch::<_, 1, 2, 1>::new(&mut ledger)
        .expect("credits")
        .bind_in(Vacant::new(&mut place), [(lane, 5), (lane, 6)])
        .expect("owners");
    region::Seed::scope(&mut (), |seed, ()| {
        let mut fill = mem::MaybeUninit::uninit();
        let runs = group::Fill::new_in(
            bound,
            Vacant::new(&mut fill),
            seed.token(),
            [((), Counted(&drops)), ((), Counted(&drops))],
            [[Counted(&drops)], [Counted(&drops)]],
        );
        let ControlFlow::Continue((((), head), seat)) = runs.next() else {
            panic!("first run");
        };
        let (place, lent) = seat.vacant();
        let held = place.insert(head);
        drop(lent);
        assert_eq!(drops.get(), Some(3));
        drop(held);
        assert_eq!(drops.get(), Some(4));
    });
    assert_eq!((ledger.available(), ledger.lane_len(lane)), (4, 0));
    assert!(ledger.get(5, lane).is_none() && ledger.get(6, lane).is_none());
    group::Batch::<_, 1, 2, 1>::new(&mut ledger)
        .expect("refunded credits")
        .bind([(lane, 5), (lane, 6)])
        .expect("refunded owners")
        .insert(
            [Counted(&drops), Counted(&drops)],
            [[Counted(&drops)], [Counted(&drops)]],
        );
    drop(ledger);
    assert_eq!(drops.get(), Some(8));
}

#[test]
fn drops_full_fill() {
    let drops = Cell::new(Some(0));
    let lane = Index::<1>::at::<0>();
    let capacity = capacity::Count::try_from(2).expect("capacity");
    let mut ledger = Ledger::<Counted<&Cell<Option<usize>>>, 1>::try_new(capacity).expect("ledger");
    let mut place = mem::MaybeUninit::uninit();
    let bound = group::Batch::<_, 1, 1, 1>::new(&mut ledger)
        .expect("credits")
        .bind_in(Vacant::new(&mut place), [(lane, 5)])
        .expect("owner");
    region::Seed::scope(&mut (), |seed, ()| {
        let mut fill = mem::MaybeUninit::uninit();
        let runs = group::Fill::new_in(
            bound,
            Vacant::new(&mut fill),
            seed.token(),
            [((), Counted(&drops))],
            [[Counted(&drops)]],
        );
        let ControlFlow::Continue((((), head), seat)) = runs.next() else {
            panic!("run");
        };
        let (place, lent) = seat.vacant();
        let ControlFlow::Continue((tail, seat)) = lent.insert(place.insert(head)).next() else {
            panic!("tail");
        };
        let (place, lent) = seat.vacant();
        let ControlFlow::Break(runs) = lent.insert(place.insert(tail)).next() else {
            panic!("run end");
        };
        let ControlFlow::Break(full) = runs.next() else {
            panic!("full");
        };
        assert_eq!(drops.get(), Some(0));
        drop(full);
    });
    assert_eq!(
        (drops.get(), ledger.available(), ledger.lane_len(lane)),
        (Some(2), 2, 0)
    );
}

#[test]
fn isolates_live_ledgers() {
    let lane = Index::<1>::at::<0>();
    let count = capacity::Count::try_from(2).expect("capacity");
    let mut first = Ledger::<u32, 1>::try_new(count).expect("first");
    let mut second = Ledger::<u32, 1>::try_new(count).expect("second");
    first.push_back(lane, 7, 11).expect("first value");
    second.push_back(lane, 7, 22).expect("second value");
    let (value, vacancy) = first.bind_front(lane).expect("first head").take();
    assert_eq!(second.pop_front(lane, 7), Some(22));
    second.push_back(lane, 8, 33).expect("reuse");
    vacancy.restore(value);
    assert_eq!(first.pop_front(lane, 7), Some(11));
    assert_eq!(second.pop_front(lane, 8), Some(33));
    assert_eq!((first.available(), second.available()), (2, 2));
}

#[test]
fn forgets_owner_vacancy() {
    let capacity = capacity::Count::try_from(3).expect("tagged capacity");
    let mut ledger = Ledger::<Box<u64>, 1>::try_new(capacity).expect("ledger allocation");
    let lane = Index::at::<0>();
    for value in [10, 20] {
        assert!(ledger.push_back(lane, 7, Box::new(value)).is_ok());
    }
    for expected in [Some(20), None] {
        let (value, vacancy) = ledger.bind_front(lane).expect("queued front").take();
        mem::forget(vacancy);
        drop(value);
        assert_eq!(ledger.get(7, lane).map(|value| **value), expected);
        assert_eq!(ledger.lane_len(lane), usize::from(expected.is_some()));
    }
    assert!(ledger.push_back(lane, 7, Box::new(30)).is_ok());
    assert_eq!(ledger.pop_front(lane, 7).map(|value| *value), Some(30));
}

#[test]
fn retires_detached_slots() {
    let drops = Cell::new(Some(0));
    let capacity = capacity::Count::try_from(3).expect("capacity");
    let mut ledger = Ledger::try_new(capacity).expect("ledger");
    let lane = Index::<1>::at::<0>();
    for _ in 0..3 {
        assert!(ledger.push_back(lane, 7, common::Counted(&drops)).is_ok());
    }
    drop(ledger.bind_front(lane).expect("first").unlink());
    assert_eq!((ledger.available(), drops.get()), (1, Some(1)));
    ledger.bind_front(lane).expect("second").unlink().forget();
    mem::forget(ledger.bind_front(lane).expect("last").unlink());
    assert_eq!((ledger.available(), ledger.lane_len(lane)), (2, 0));
    drop(ledger);
    assert_eq!(drops.get(), Some(1));
}

#[test]
fn publishes_empty_batch() {
    let capacity = capacity::Count::new(Count::new(0));
    let mut ledger = Ledger::<usize, 1>::try_new(capacity).expect("empty ledger");
    assert!(group::Batch::<_, 1, 0, { usize::MAX }>::new(&mut ledger).is_ok());
    group::Batch::<_, 1, 0>::new(&mut ledger)
        .expect("empty batch")
        .bind([])
        .expect("empty owners")
        .insert([], []);
    assert!(ledger.is_empty());
    assert_eq!(ledger.available(), 0);
}

#[test]
fn publishes_linked_batch() {
    let capacity = capacity::Count::try_from(6).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 2>::try_new(capacity).expect("ledger allocation");
    let first = Index::at::<0>();
    let second = Index::at::<1>();
    assert!(
        (ledger.push_back(first, 9, 1)).is_ok(),
        "required fixture outcome"
    );
    let mut places = [None; 4];
    Tracker::assert_idle(|| {
        let mut place = mem::MaybeUninit::uninit();
        let bound = group::Batch::<_, _, 4>::new(&mut ledger)
            .expect("the prepared batch must be available")
            .bind_in(
                Vacant::new(&mut place),
                [(first, 9), (second, 2), (first, 9), (first, 3)],
            )
            .expect("the whole owner batch must bind");
        region::Seed::scope(&mut (), |seed, ()| {
            let mut fill = mem::MaybeUninit::uninit();
            let mut runs = group::Fill::new_in(
                bound,
                Vacant::new(&mut fill),
                seed.token(),
                [(0, 2), (1, 3), (2, 4), (3, 5)],
                [[]; 4],
            );
            let full = loop {
                let ((at, mut value), mut seat): ((usize, _), _) = match runs.next() {
                    ControlFlow::Continue(run) => run,
                    ControlFlow::Break(full) => break full,
                };
                runs = loop {
                    places[at] = Some(value);
                    let (place, lent) = seat.vacant();
                    (value, seat) = match lent.insert(place.insert(value)).next() {
                        ControlFlow::Continue(cell) => cell,
                        ControlFlow::Break(runs) => break runs,
                    };
                };
            };
            full.publish();
        });
    });
    let mut same = ledger.iter_owner(9, first);
    assert_eq!(same.next(), Some(&1));
    let rows = [
        same.next(),
        ledger.get(2, second),
        same.next(),
        ledger.get(3, first),
    ];
    assert_eq!(places, rows.map(|slot| slot.copied()));
    assert!(ledger.pop_front(second, 2) == Some(3));
    for (owner, value) in [(9, 1), (9, 2), (9, 4), (3, 5)] {
        assert!(ledger.pop_front(first, owner) == Some(value));
    }
    assert!(ledger.is_empty());
    assert_eq!(ledger.available(), 6);
}

#[test]
fn publishes_owner_run() {
    let cap = capacity::Count::try_from(4).expect("capacity");
    let mut ledger = Ledger::<u8, 1>::try_new(cap).expect("ledger");
    let lane = Index::at::<0>();
    assert!(ledger.push_back(lane, 7, 1).is_ok());
    assert!(ledger.push_back(lane, 8, 2).is_ok());
    let mut place = mem::MaybeUninit::uninit();
    let first = group::Batch::<_, 1, 1, 1>::new(&mut ledger).expect("two slots");
    drop(
        first
            .bind_in(Vacant::new(&mut place), [(lane, 9)])
            .expect("new owner"),
    );
    let mut place = mem::MaybeUninit::uninit();
    let next = group::Batch::<_, 1, 1, 1>::new(&mut ledger).expect("returned slots");
    next.bind_in(Vacant::new(&mut place), [(lane, 7)])
        .expect("existing owner")
        .into_inner()
        .insert([3], [[4]]);
    assert_eq!(ledger.lane_len(lane), 4);
    assert!(ledger.iter_owner(7, lane).copied().eq([1, 3, 4]));
    for (owner, value) in [(7, 1), (8, 2), (7, 3), (7, 4)] {
        assert_eq!(ledger.pop_front(lane, owner), Some(value));
    }
    assert!(ledger.get(9, lane).is_none());
    assert_eq!(ledger.available(), 4);
}

#[test]
fn rolls_back_batch() {
    let capacity = capacity::Count::try_from(6).expect("tagged capacity");
    let mut ledger = Ledger::<Box<u64>, 1>::try_new(capacity).expect("ledger allocation");
    let lane = Index::at::<0>();
    for key in [1, 2] {
        assert!(ledger.push_back(lane, key, Box::new(key)).is_ok());
        let mut drain = Drain::new(&mut ledger, key, lane).expect("owner");
        assert_eq!(
            *drain.next_entry().expect("entry").remove().into_inner(),
            key
        );
        mem::forget(drain);
    }
    assert!(ledger.push_back(lane, 3, Box::new(3)).is_ok());
    let keys = [4, 4, 1 << 63, 5, 6];
    let result = group::Batch::<_, 1, 5>::new(&mut ledger)
        .expect("entry capacity")
        .bind(keys.map(|key| (lane, key)));
    let error = result.err().expect("owner capacity");
    assert_eq!(
        error,
        group::Error::Owners {
            lane,
            capacity,
            key: 6
        }
    );
    assert_eq!(ledger.available(), 5);
    assert_eq!(ledger.get(3, lane).map(|value| **value), Some(3));
    for key in [7, 8, 9] {
        assert!(ledger.push_back(lane, key, Box::new(key)).is_ok());
    }
    for expected in [3, 7, 8, 9] {
        assert_eq!(
            ledger.pop_front(lane, expected).map(|value| *value),
            Some(expected),
        );
    }
}

#[test]
fn clears_owned_slots() {
    let capacity = capacity::Count::try_from(6).expect("tagged capacity");
    let mut ledger = Ledger::<u64, 1>::try_new(capacity).expect("ledger allocation");
    let keys = [1, 128, 0, u64::MAX, 129, 1];
    for key in keys {
        assert!(
            (ledger.push_back(Index::at::<0>(), key, key)).is_ok(),
            "required fixture outcome"
        );
    }
    let pointer = ptr::from_ref(ledger.front(Index::at::<0>()).expect("first value"));
    let mut released = Vec::with_capacity(keys.len());
    Tracker::assert_idle(|| {
        let mut all = Clear::new(&mut ledger);
        while let Some(value) = all.next_entry() {
            if released.is_empty() {
                assert_eq!(ptr::from_ref(&*value), pointer);
            }
            released.push(value.into_inner());
        }
    });
    assert_eq!(released, keys);
    assert_eq!(ledger.lane_len(Index::at::<0>()), 0);
    assert_eq!(ledger.available(), keys.len());
    for key in keys {
        assert!(ledger.get(key, Index::at::<0>()).is_none());
        assert!(
            (ledger.push_back(Index::at::<0>(), key, key)).is_ok(),
            "required fixture outcome"
        );
        assert!(ledger.pop_front(Index::at::<0>(), key) == Some(key));
    }
    assert!(Clear::new(&mut ledger).next_entry().is_none());
    assert_eq!(released, keys, "clearing an empty ledger releases nothing");
}
#[test]
fn commits_and_reuses_node() {
    let capacity = capacity::Count::try_from(1).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 1>::try_new(capacity).expect("ledger allocation");
    assert!(
        (ledger.push_back(Index::at::<0>(), 7, 70)).is_ok(),
        "required fixture outcome"
    );
    {
        let taken = ledger
            .bind_front(Index::at::<0>())
            .map(group::Front::take)
            .expect("the seeded front must resolve");
        assert_eq!(taken.0, 70);
    }
    assert_eq!(ledger.lane_len(Index::at::<0>()), 0);
    assert!(
        (ledger.push_back(Index::at::<0>(), 8, 80)).is_ok(),
        "required fixture outcome"
    );
    assert!(ledger.pop_front(Index::at::<0>(), 8) == Some(80));
}
#[test]
fn proves_capacity_domain() {
    let maximum = Count::new(u32::MAX - 1);
    assert!(
        (capacity::Count::<2>::try_from(maximum)).is_ok(),
        "required fixture outcome"
    );
    assert!(matches!(capacity::Count::<2>::try_from(Count::MAX),
        Err(error) if error.requested() == u32::MAX as usize));
}

#[test]
fn rejects_lane_extent() {
    assert_eq!(
        capacity::Count::<{ usize::MAX }>::try_from(Count::new(1)),
        Err(capacity::Error::Tagged { requested: 1 }),
    );
    if usize::BITS > u32::BITS {
        assert!(matches!(
            capacity::Count::<{ usize::MAX }>::try_from(usize::MAX),
            Err(capacity::Error::Domain(error)) if error.requested() == usize::MAX
        ));
    }
}

#[test]
fn keeps_borrowed_address() {
    let source = String::from("lexical-owner");
    let pointer = source.as_ptr();
    let capacity = capacity::Count::try_from(1).expect("tagged capacity");
    let mut ledger = Ledger::<&str, 1>::try_new(capacity).expect("ledger allocation");
    assert!(
        (ledger.push_back(Index::at::<0>(), 1, source.as_str())).is_ok(),
        "required fixture outcome"
    );
    let retained = ledger
        .pop_front(Index::at::<0>(), 1)
        .expect("the borrowed front must resolve");
    assert_eq!(retained.as_ptr(), pointer);
    assert_eq!(retained, "lexical-owner");
}
#[test]
fn cancels_prepared_owners() {
    let capacity = capacity::Count::try_from(8).expect("tagged capacity");
    let mut ledger = Ledger::<u64, 1>::try_new(capacity).expect("ledger allocation");
    for key in [0, 128, 129] {
        assert!(
            (ledger.push_back(Index::at::<0>(), key, key)).is_ok(),
            "required fixture outcome"
        );
    }
    let before = ledger.available();
    let ((), usage) = Tracker::usage(|| {
        for key in [256, 64, 130, 129, 0, u64::MAX] {
            assert!(
                group::Batch::<_, 1, 3>::new(&mut ledger)
                    .and_then(|slot| {
                        slot.bind([key, key ^ (1 << 63), key].map(|key| (Index::at::<0>(), key)))
                    })
                    .is_ok(),
                "queue group must fit its declared capacity"
            );
            assert_eq!(ledger.available(), before);
            for key in [0, 128, 129] {
                assert!(ledger.get(key, Index::at::<0>()) == Some(&key));
            }
        }
    });
    assert_eq!(usage, (0, 0));
    for key in [0, 128, 129] {
        assert!(ledger.pop_front(Index::at::<0>(), key) == Some(key));
    }
    assert!(ledger.is_empty());
    assert!(
        group::Batch::<_, 1, 1>::new(&mut ledger)
            .and_then(|slot| slot.bind([(Index::at::<0>(), 42)]))
            .is_ok(),
        "queue group must fit its declared capacity"
    );
    assert!(ledger.get(42, Index::at::<0>()).is_none());
    assert_eq!(ledger.available(), 8);
    assert!(
        (ledger.push_back(Index::at::<0>(), 43, 43)).is_ok(),
        "required fixture outcome"
    );
    assert!(ledger.pop_front(Index::at::<0>(), 43) == Some(43));
}
#[test]
fn preserves_sparse_lookup() {
    let capacity = capacity::Count::try_from(66).expect("tagged capacity");
    let mut ledger = Ledger::<u64, 1>::try_new(capacity).expect("ledger allocation");
    let keys: Vec<_> = iter::once(0)
        .chain((0..64).map(|bit| 1u64 << bit))
        .collect();
    for key in keys.iter().copied() {
        assert!(
            (ledger.push_back(Index::at::<0>(), key, key)).is_ok(),
            "required fixture outcome"
        );
    }
    for key in keys.iter().step_by(2).copied() {
        let mut drain = Drain::new(&mut ledger, key, Index::at::<0>()).expect("owner lane");
        assert_eq!(
            drain.next_entry().expect("entry").remove().into_inner(),
            key
        );
        assert!(drain.next_entry().is_none());
    }
    for key in keys.iter().skip(1).step_by(2).copied() {
        assert!(ledger.iter_owner(key, Index::at::<0>()).copied().eq([key]));
    }
    for key in keys.iter().skip(1).step_by(2).rev().copied() {
        let mut drain = Drain::new(&mut ledger, key, Index::at::<0>()).expect("owner lane");
        assert_eq!(
            drain.next_entry().expect("entry").remove().into_inner(),
            key
        );
        assert!(drain.next_entry().is_none());
    }
    assert_eq!(ledger.lane_len(Index::at::<0>()), 0);
}
#[test]
fn preserves_dense_chains() {
    let capacity = capacity::Count::try_from(512).expect("tagged capacity");
    let mut ledger = Ledger::<u64, 1>::try_new(capacity).expect("ledger allocation");
    let keys: Vec<_> = (0u64..512)
        .map(|key| key.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(17))
        .collect();
    for key in keys.iter().copied() {
        assert!(
            (ledger.push_back(Index::at::<0>(), key, key)).is_ok(),
            "required fixture outcome"
        );
    }
    for key in keys.iter().rev().copied() {
        assert!(ledger.iter_owner(key, Index::at::<0>()).copied().eq([key]));
        let mut drain = Drain::new(&mut ledger, key, Index::at::<0>()).expect("owner lane");
        assert_eq!(
            drain.next_entry().expect("entry").remove().into_inner(),
            key
        );
        assert!(drain.next_entry().is_none());
    }
    assert_eq!(ledger.lane_len(Index::at::<0>()), 0);
    assert_eq!(ledger.available(), 512);
}
#[test]
fn drop_finishes_extraction() {
    let capacity = capacity::Count::try_from(3).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 2>::try_new(capacity).expect("ledger allocation");
    for value in 10..13 {
        assert!(
            (ledger.push_back(Index::at::<0>(), 7, value)).is_ok(),
            "required fixture outcome"
        );
    }
    {
        let taken = ledger
            .bind_front(Index::at::<0>())
            .map(group::Front::take)
            .expect("the seeded owner must resolve its first value");
        assert_eq!(taken.0, 10);
    }
    assert_eq!(ledger.lane_len(Index::at::<0>()), 2);
    assert_eq!(ledger.available(), 1);
    assert!(ledger.get(7, Index::at::<0>()) == Some(&11));
    let mut next = 11;
    {
        let mut drain = Drain::new(&mut ledger, 7, Index::at::<0>()).expect("owner lane");
        while let Some(item) = drain.next_entry() {
            assert_eq!(item.remove().into_inner(), next);
            next += 1;
        }
    }
    assert_eq!(next, 13);
    assert_eq!(ledger.available(), 3);
    assert!(
        (ledger.push_back(Index::at::<1>(), 8, 80)).is_ok(),
        "required fixture outcome"
    );
    assert!(ledger.pop_front(Index::at::<1>(), 8) == Some(80));
}
#[test]
fn cancels_owner_insertion() {
    for keys in [[0, 1, 1u64 << 63], [0, 1u64 << 63, 1u64 << 62], [0, 1, 0]] {
        let capacity = capacity::Count::try_from(3).expect("tagged capacity");
        let mut ledger = Ledger::<u64, 1>::try_new(capacity).expect("ledger allocation");
        for key in &keys[..2] {
            assert!(
                (ledger.push_back(Index::at::<0>(), *key, *key)).is_ok(),
                "required fixture outcome"
            );
        }
        Tracker::assert_idle(|| {
            let vacant =
                group::Batch::<_, 1, 1>::new(&mut ledger).expect("the third slot can be reserved");
            let entry = vacant.bind([(Index::at::<0>(), keys[2])]);
            assert!(entry.is_ok());
        });
        assert_eq!(ledger.available(), 1);
        assert_eq!(ledger.lane_len(Index::at::<0>()), 2);
        assert!(
            (ledger.push_back(Index::at::<0>(), keys[2], 99)).is_ok(),
            "required fixture outcome"
        );
        for key in &keys[..2] {
            assert!(ledger.pop_front(Index::at::<0>(), *key) == Some(*key));
        }
        assert!(ledger.pop_front(Index::at::<0>(), keys[2]) == Some(99));
        assert_eq!(ledger.available(), 3);
    }
    let capacity = capacity::Count::try_from(1).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 1>::try_new(capacity).expect("ledger allocation");
    assert!(
        group::Batch::<_, 1, 1>::new(&mut ledger)
            .and_then(|slot| slot.bind([(Index::at::<0>(), 7)]))
            .is_ok(),
        "queue group must fit its declared capacity"
    );
    assert_eq!(ledger.available(), 1);
    assert!(ledger.get(7, Index::at::<0>()).is_none());
    assert!(
        (ledger.push_back(Index::at::<0>(), 8, 80)).is_ok(),
        "required fixture outcome"
    );
    assert!(ledger.pop_front(Index::at::<0>(), 8) == Some(80));
}
