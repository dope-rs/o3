pub mod common;

use core::iter;
use std::{array, cell::Cell, mem, ops::ControlFlow, ptr};

use common::{
    Counted,
    alloc::system::Tracker,
    depot::queue::group::{Owned as _, Singletons as _},
};
use o3::{
    base::cell::region,
    depot::{
        array::Index,
        capacity::Count,
        queue::{
            group::{
                self, Ledger, capacity,
                drain::{Clear, Drain},
            },
            links::raw::Chain,
            tagged::Domain,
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
    assert!(
        ledger
            .owner(7)
            .expect("owner")
            .iter(lane)
            .copied()
            .eq(0..256)
    );
    for value in 0..256 {
        assert_eq!(ledger.pop_front(lane, 7), Some(value));
    }
    assert_eq!(ledger.available(), 256);
}

enum Stage {
    Run,
    Seat,
    Lent,
    Full,
}

fn cancel_fill<const K: usize, const R: usize>(
    stage: Stage,
    keys: [u64; K],
    retry: Option<[u64; K]>,
) {
    let slots = K * (R + 1);
    let drops = Cell::new(Some(0));
    let lane = Index::<1>::at::<0>();
    let cap = capacity::Count::try_from(slots).expect("capacity");
    let mut ledger = Ledger::try_new(cap).expect("ledger");
    let mut place = mem::MaybeUninit::uninit();
    let bound = group::Batch::<_, 1, K, R>::new(&mut ledger)
        .expect("credit")
        .bind_in(Vacant::new(&mut place), keys.map(|key| (lane, key)))
        .expect("owners");
    region::Seed::scope(&mut (), |seed, ()| {
        let mut fill = mem::MaybeUninit::uninit();
        let runs = group::Fill::new_in(
            bound,
            Vacant::new(&mut fill),
            seed.token(),
            keys.map(|_| ((), Counted(&drops))),
            keys.map(|_| array::from_fn(|_| Counted(&drops))),
        );
        let (((), head), seat) = runs.next().continue_value().expect("first run");
        let (place, lent) = seat.vacant();
        let held = place.insert(head);
        if matches!(stage, Stage::Lent) {
            drop(lent);
            assert_eq!(drops.get(), Some(slots - 1));
            drop(held);
            assert_eq!(drops.get(), Some(slots));
            return;
        }
        let run = lent.insert(held);
        if matches!(stage, Stage::Run) {
            drop(run);
            return;
        }
        let (tail, seat) = run.next().continue_value().expect("first tail");
        if matches!(stage, Stage::Seat) {
            assert_eq!(drops.get(), Some(0));
            drop(seat);
            assert_eq!(drops.get(), Some(slots - 1));
            drop(tail);
            return;
        }
        let (place, lent) = seat.vacant();
        let runs = lent
            .insert(place.insert(tail))
            .next()
            .break_value()
            .expect("run end");
        let full = runs.next().break_value().expect("full");
        assert_eq!(drops.get(), Some(0));
        drop(full);
    });
    assert_eq!(
        (drops.get(), ledger.available(), ledger.lane_len(lane)),
        (Some(slots), slots, 0)
    );
    for key in keys {
        assert!(ledger.get(key, lane).is_none());
    }
    if let Some(keys) = retry {
        group::Batch::<_, 1, K, R>::new(&mut ledger)
            .expect("refunded credits")
            .bind(keys.map(|key| (lane, key)))
            .expect("refunded owners")
            .insert(
                keys.map(|_| Counted(&drops)),
                keys.map(|_| array::from_fn(|_| Counted(&drops))),
            );
        drop(ledger);
        assert_eq!(drops.get(), Some(2 * slots));
    }
}

#[test]
fn drops_declined_once() {
    cancel_fill::<1, 0>(Stage::Run, [11], Some([12]));
}

#[test]
fn drops_partial_fill() {
    cancel_fill::<2, 1>(Stage::Seat, [5, 6], None);
}

#[test]
fn drops_held_place() {
    cancel_fill::<2, 1>(Stage::Lent, [5, 6], Some([5, 6]));
}

#[test]
fn drops_full_fill() {
    cancel_fill::<1, 1>(Stage::Full, [5], None);
}

#[test]
fn isolates_live_ledgers() {
    let lane = Index::<1>::at::<0>();
    let count = capacity::Count::try_from(2).expect("capacity");
    let mut first = Ledger::<u32, 1>::try_new(count).expect("first");
    let mut second = Ledger::<u32, 1>::try_new(count).expect("second");
    first.push_back(lane, 7, 11).expect("first value");
    second.push_back(lane, 7, 22).expect("second value");
    let pending = group::Batch::<_, 1, 1>::new(&mut first)
        .expect("free row")
        .bind([(lane, 8)])
        .expect("fresh owner");
    second.push_back(lane, 8, 44).expect("second branch");
    {
        let mut drain = Drain::new(&mut second, 8, lane).expect("second owner");
        assert_eq!(drain.next_entry().expect("row").remove().into_inner(), 44);
    }
    assert!(second.owner(8).is_none());
    drop(pending);
    assert!(first.owner(8).is_none());
    assert_eq!(first.get(7, lane), Some(&11));
    assert_eq!(first.available(), 1);
    first.push_back(lane, 8, 55).expect("reuse cancelled row");
    let (value, vacancy) = first.bind_front(lane).expect("first head").take();
    assert_eq!(second.pop_front(lane, 7), Some(22));
    second.push_back(lane, 8, 33).expect("reuse");
    vacancy.restore(value);
    assert_eq!(first.pop_front(lane, 7), Some(11));
    assert_eq!(first.pop_front(lane, 8), Some(55));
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

fn empty<const N: usize>(ledger: &mut Ledger<usize, N>) {
    group::Batch::<_, N, 0>::new(ledger)
        .expect("empty batch")
        .bind([])
        .expect("empty owners")
        .insert([], []);
    assert!(ledger.is_empty());
    assert_eq!(ledger.available(), 0);
}

#[test]
fn publishes_empty_batch() {
    let capacity = capacity::Count::new(Count::new(0));
    let mut ledger = Ledger::<usize, 1>::try_new(capacity).expect("empty ledger");
    assert!(group::Batch::<_, 1, 0, { usize::MAX }>::new(&mut ledger).is_ok());
    empty(&mut ledger);
    let count = capacity::Count::<0>::try_from(0usize).expect("zero capacity");
    empty(&mut Ledger::try_new(count).expect("empty ledger"));
}

#[test]
fn publishes_linked_batch() {
    let capacity = capacity::Count::try_from(6).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 2>::try_new(capacity).expect("ledger allocation");
    let first = Index::at::<0>();
    let second = Index::at::<1>();
    ledger.push_back(first, 9, 1).expect("first");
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
                let ((at, value), seat): ((usize, _), _) = match runs.next() {
                    ControlFlow::Continue(run) => run,
                    ControlFlow::Break(full) => break full,
                };
                let (mut place, lent) = seat.vacant();
                places[at] = Some((value, place.as_mut_ptr().cast_const()));
                runs = lent
                    .insert(place.insert(value))
                    .next()
                    .break_value()
                    .expect("no tail");
            };
            full.publish();
        });
    });
    let mut same = ledger.owner(9).expect("owner").iter(first);
    assert_eq!(same.next(), Some(&1));
    let rows = [
        same.next(),
        ledger.get(2, second),
        same.next(),
        ledger.get(3, first),
    ];
    assert_eq!(
        places,
        rows.map(|slot| slot.map(|value| (*value, ptr::from_ref(value))))
    );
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
    for key in [9, 7] {
        let mut place = mem::MaybeUninit::uninit();
        let run = group::Batch::<_, 1, 1, 1>::new(&mut ledger)
            .expect("two slots")
            .bind_in(Vacant::new(&mut place), [(lane, key)])
            .expect("owner");
        if key == 7 {
            run.into_inner().insert([3], [[4]]);
        }
    }
    assert_eq!(ledger.lane_len(lane), 4);
    assert!(
        ledger
            .owner(7)
            .expect("owner")
            .iter(lane)
            .copied()
            .eq([1, 3, 4])
    );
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
    assert!(
        ledger
            .owner(1)
            .expect("retained owner")
            .iter(lane)
            .next()
            .is_none()
    );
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
    let keys = [1, 128, 0, u64::MAX, 129, 1];
    let mut ledger = Ledger::try_seed(6, &keys).expect("ledger");
    let lane = Index::at::<0>();
    let pointer = ptr::from_ref(ledger.front(lane).expect("first value"));
    let mut released = [0; 6];
    Tracker::assert_idle(|| {
        let mut all = Clear::new(&mut ledger);
        for (at, slot) in released.iter_mut().enumerate() {
            let value = all.next_entry().expect("row");
            if at == 0 {
                assert_eq!(ptr::from_ref(&*value), pointer);
            }
            *slot = value.into_inner();
        }
        assert!(all.next_entry().is_none());
    });
    assert_eq!(released, keys);
    assert_eq!(ledger.lane_len(lane), 0);
    assert_eq!(ledger.available(), keys.len());
    for key in keys {
        assert!(ledger.get(key, lane).is_none());
        ledger.push_back(lane, key, key).expect("reuse");
        assert_eq!(ledger.pop_front(lane, key), Some(key));
    }
    assert!(Clear::new(&mut ledger).next_entry().is_none());
    assert_eq!(released, keys, "clearing an empty ledger releases nothing");
}

fn extract<const N: usize>(first: usize, slots: usize, reuse: Index<N>) {
    let lane = Index::at::<0>();
    let cap = capacity::Count::try_from(slots).expect("capacity");
    let mut ledger = Ledger::<usize, N>::try_new(cap).expect("ledger");
    let values = first..first + slots;
    for value in values.clone() {
        ledger.push_back(lane, 7, value).expect("row");
    }
    let (value, vacancy) = ledger.bind_front(lane).expect("front").take();
    assert_eq!(value, first);
    drop(vacancy);
    assert_eq!((ledger.lane_len(lane), ledger.available()), (slots - 1, 1));
    if slots > 1 {
        assert_eq!(ledger.get(7, lane), Some(&(first + 1)));
        let mut drain = Drain::new(&mut ledger, 7, lane).expect("owner lane");
        for expected in values.skip(1) {
            let item = drain.next_entry().expect("successor");
            assert_eq!(item.remove().into_inner(), expected);
        }
        assert!(drain.next_entry().is_none());
    }
    assert_eq!(ledger.available(), slots);
    ledger.push_back(reuse, 8, 80).expect("reuse");
    assert_eq!(ledger.pop_front(reuse, 8), Some(80));
}

#[test]
fn commits_and_reuses_node() {
    extract(70, 1, Index::<1>::at::<0>());
}

#[test]
fn drop_finishes_extraction() {
    extract(10, 3, Index::<2>::at::<1>());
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
    let one = Count::new(1);
    assert!(capacity::Count::<255>::try_from(one).is_ok());
    assert_eq!(
        capacity::Count::<256>::try_from(one),
        Err(capacity::Error::Tagged { requested: 1 }),
    );
    assert!(Domain::<[Chain; 256]>::try_from(one).is_ok());
    assert_eq!(
        capacity::Count::<{ usize::MAX }>::try_from(one),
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

fn cancel<V, const K: usize>(ledger: &mut Ledger<V, 1>, keys: [u64; K], free: usize) {
    let batch = group::Batch::<_, 1, K>::new(ledger).expect("credit");
    drop(
        batch
            .bind(keys.map(|key| (Index::at::<0>(), key)))
            .expect("owners"),
    );
    assert_eq!(ledger.available(), free);
}

#[test]
fn cancels_prepared_owners() {
    let lane = Index::at::<0>();
    let keys = [0, 128, 129];
    let mut ledger = Ledger::try_seed(8, &keys).expect("ledger");
    let before = ledger.available();
    let ((), usage) = Tracker::usage(|| {
        for key in [256, 64, 130, 129, 0, u64::MAX] {
            cancel(&mut ledger, [key, key ^ (1 << 63), key], before);
            for key in keys {
                assert_eq!(ledger.get(key, lane), Some(&key));
            }
        }
    });
    assert_eq!(usage, (0, 0));
    for key in keys {
        assert_eq!(ledger.pop_front(lane, key), Some(key));
    }
    assert!(ledger.is_empty());
    cancel(&mut ledger, [42], 8);
    assert!(ledger.get(42, lane).is_none());
    ledger.push_back(lane, 43, 43).expect("reuse");
    assert_eq!(ledger.pop_front(lane, 43), Some(43));
}

#[test]
fn preserves_sparse_lookup() {
    let keys: Vec<_> = iter::once(0)
        .chain((0..64).map(|bit| 1u64 << bit))
        .collect();
    let mut ledger = Ledger::try_seed(66, &keys).expect("ledger");
    for &key in keys.iter().step_by(2) {
        assert_eq!(ledger.drain_only(key), Some(key));
    }
    let pending = keys.iter().skip(1).step_by(2);
    for &key in pending.clone() {
        ledger.check_only(key);
    }
    for &key in pending.rev() {
        assert_eq!(ledger.drain_only(key), Some(key));
    }
    assert_eq!(ledger.lane_len(Index::at::<0>()), 0);
}
#[test]
fn preserves_dense_chains() {
    let keys: Vec<_> = (0u64..512)
        .map(|key| key.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(17))
        .collect();
    let mut ledger = Ledger::try_seed(512, &keys).expect("ledger");
    for &key in keys.iter().rev() {
        ledger.check_only(key);
        assert_eq!(ledger.drain_only(key), Some(key));
    }
    assert_eq!(ledger.lane_len(Index::at::<0>()), 0);
    assert_eq!(ledger.available(), 512);
}
#[test]
fn cancels_owner_insertion() {
    let lane = Index::at::<0>();
    for keys in [[0, 1, 1u64 << 63], [0, 1u64 << 63, 1u64 << 62], [0, 1, 0]] {
        let mut ledger = Ledger::try_seed(3, &keys[..2]).expect("ledger");
        Tracker::assert_idle(|| cancel(&mut ledger, [keys[2]], 1));
        assert_eq!(ledger.lane_len(lane), 2);
        ledger.push_back(lane, keys[2], 99).expect("reuse");
        for &key in &keys[..2] {
            assert_eq!(ledger.pop_front(lane, key), Some(key));
        }
        assert_eq!(ledger.pop_front(lane, keys[2]), Some(99));
        assert_eq!(ledger.available(), 3);
    }
    let capacity = capacity::Count::try_from(1).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 1>::try_new(capacity).expect("ledger allocation");
    cancel(&mut ledger, [7], 1);
    assert!(ledger.get(7, lane).is_none());
    ledger.push_back(lane, 8, 80).expect("reuse");
    assert_eq!(ledger.pop_front(lane, 8), Some(80));
}
