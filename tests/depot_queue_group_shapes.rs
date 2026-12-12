pub mod common;

use std::{array, mem, ops::ControlFlow};

use common::depot::queue::group::Owned as _;
use o3::{
    base::cell::region,
    depot::{
        array::Index,
        queue::group::{self, Ledger, capacity, drain::Drain},
    },
    mem::slot::Vacant,
};

const OWNERS: [u64; 3] = [7, 8, 1 << 63];
const SLOTS: usize = 32;

type Model = [Vec<(u64, u32)>; 2];

fn lanes() -> [Index<2>; 2] {
    [Index::at::<0>(), Index::at::<1>()]
}

fn ledger() -> Ledger<u32, 2> {
    Ledger::try_new(capacity::Count::try_from(SLOTS).expect("capacity")).expect("ledger")
}

fn reserve<const K: usize, const R: usize>(
    ledger: &mut Ledger<u32, 2>,
    owners: [(usize, u64); K],
    values: Option<[(u32, [u32; R]); K]>,
) {
    let lanes = lanes();
    let mut place = mem::MaybeUninit::uninit();
    let bound = group::Batch::<_, 2, K, R>::new(ledger)
        .expect("entry capacity")
        .bind_in(
            Vacant::new(&mut place),
            owners.map(|(lane, owner)| (lanes[lane], owner)),
        )
        .expect("owner capacity");
    let Some(values) = values else { return };
    region::Seed::scope(&mut (), |seed, ()| {
        let mut fill = mem::MaybeUninit::uninit();
        let mut runs = group::Fill::new_in(
            bound,
            Vacant::new(&mut fill),
            seed.token(),
            values.map(|run| ((), run.0)),
            values.map(|run| run.1),
        );
        let full = loop {
            let (((), mut value), mut seat) = match runs.next() {
                ControlFlow::Continue(run) => run,
                ControlFlow::Break(full) => break full,
            };
            runs = loop {
                let (place, lent) = seat.vacant();
                (value, seat) = match lent.insert(place.insert(value)).next() {
                    ControlFlow::Continue(cell) => cell,
                    ControlFlow::Break(runs) => break runs,
                };
            };
        };
        full.publish();
    });
}

fn publish<const K: usize, const R: usize>(
    ledger: &mut Ledger<u32, 2>,
    model: &mut Model,
    owners: [(usize, u64); K],
    first: u32,
) {
    let values: [(u32, [u32; R]); K] = array::from_fn(|run| {
        let head = first + (run * (R + 1)) as u32;
        (head, array::from_fn(|at| head + 1 + at as u32))
    });
    reserve(ledger, owners, None::<[(u32, [u32; R]); K]>);
    check(ledger, model);
    reserve(ledger, owners, Some(values));
    for ((lane, owner), (head, tail)) in owners.into_iter().zip(values) {
        model[lane].push((owner, head));
        model[lane].extend(tail.map(|value| (owner, value)));
    }
    check(ledger, model);
}

fn check(ledger: &Ledger<u32, 2>, model: &Model) {
    let queued: usize = model.iter().map(Vec::len).sum();
    assert_eq!(ledger.available(), SLOTS - queued);
    assert_eq!(ledger.is_empty(), queued == 0);
    for (lane, expected) in lanes().into_iter().zip(model) {
        assert_eq!(ledger.lane_len(lane), expected.len());
        assert_eq!(ledger.front(lane), expected.first().map(|entry| &entry.1));
        for owner in OWNERS {
            let chain = expected.iter().filter(|entry| entry.0 == owner);
            assert!(
                ledger
                    .iter_owner(owner, lane)
                    .eq(chain.map(|entry| &entry.1))
            );
        }
    }
}

fn retire(ledger: &mut Ledger<u32, 2>, model: &mut Model, by_owner: bool) {
    for (at, lane) in lanes().into_iter().enumerate() {
        if by_owner {
            for owner in OWNERS {
                let expected: Vec<_> = model[at].iter().filter(|entry| entry.0 == owner).collect();
                let mut drained = Vec::with_capacity(expected.len());
                if let Some(mut drain) = Drain::new(ledger, owner, lane) {
                    while let Some(item) = drain.next_entry() {
                        drained.push(item.remove().into_inner());
                    }
                }
                assert!(
                    drained
                        .iter()
                        .eq(expected.into_iter().map(|entry| &entry.1))
                );
                model[at].retain(|entry| entry.0 != owner);
                check(ledger, model);
            }
        } else {
            for (owner, value) in mem::take(&mut model[at]) {
                assert_eq!(ledger.pop_front(lane, owner), Some(value));
            }
        }
    }
    check(ledger, model);
    assert!(ledger.is_empty());
    assert_eq!(ledger.available(), SLOTS);
}

fn seed(ledger: &mut Ledger<u32, 2>, model: &mut Model) {
    for (lane, owner, value) in [(0, 7, 1), (0, 8, 2), (1, 7, 3), (0, 7, 4)] {
        assert!(ledger.push_back(lanes()[lane], owner, value).is_ok());
        model[lane].push((owner, value));
    }
    check(ledger, model);
}

fn single_owner<const R: usize>(by_owner: bool) {
    let mut ledger = ledger();
    let mut model = Model::default();
    publish::<1, R>(&mut ledger, &mut model, [(0, 7)], 100);
    retire(&mut ledger, &mut model, by_owner);
    seed(&mut ledger, &mut model);
    publish::<1, R>(&mut ledger, &mut model, [(0, 7)], 100);
    publish::<1, R>(&mut ledger, &mut model, [(0, 8)], 200);
    publish::<1, R>(&mut ledger, &mut model, [(1, 1 << 63)], 300);
    publish::<1, R>(&mut ledger, &mut model, [(0, 7)], 400);
    assert!(ledger.push_back(lanes()[0], 7, 500).is_ok());
    model[0].push((7, 500));
    retire(&mut ledger, &mut model, by_owner);
}

fn owner_each<const K: usize, const R: usize>(by_owner: bool) {
    let mut ledger = ledger();
    let mut model = Model::default();
    let mixed = array::from_fn(|at| (at / 2 % 2, OWNERS[at % 2]));
    let same = array::from_fn(|at| (0, OWNERS[at % 2]));
    let repeated = [(1, 8); K];
    publish::<K, R>(&mut ledger, &mut model, mixed, 100);
    retire(&mut ledger, &mut model, by_owner);
    seed(&mut ledger, &mut model);
    publish::<K, R>(&mut ledger, &mut model, mixed, 100);
    publish::<K, R>(&mut ledger, &mut model, same, 200);
    publish::<K, R>(&mut ledger, &mut model, repeated, 300);
    publish::<K, R>(&mut ledger, &mut model, mixed, 400);
    retire(&mut ledger, &mut model, by_owner);
}

#[test]
fn publishes_single_owner() {
    for by_owner in [false, true] {
        single_owner::<0>(by_owner);
        single_owner::<1>(by_owner);
        single_owner::<4>(by_owner);
    }
}

#[test]
fn publishes_owner_each() {
    for by_owner in [false, true] {
        owner_each::<1, 0>(by_owner);
        owner_each::<2, 0>(by_owner);
        owner_each::<5, 0>(by_owner);
        owner_each::<2, 2>(by_owner);
    }
}

#[test]
fn links_run_after_tail() {
    let mut ledger = ledger();
    let [first, second] = lanes();
    for (lane, owner, value) in [(first, 7, 1), (first, 8, 2), (second, 7, 3), (first, 7, 4)] {
        assert!(ledger.push_back(lane, owner, value).is_ok());
    }
    reserve(&mut ledger, [(0, 7)], Some([(10, [11, 12])]));
    assert!(ledger.iter_owner(7, first).copied().eq([1, 4, 10, 11, 12]));
    assert!(ledger.iter_owner(7, second).copied().eq([3]));
    assert!(ledger.iter_owner(8, first).copied().eq([2]));
    assert_eq!((ledger.lane_len(first), ledger.lane_len(second)), (6, 1));
    assert!(ledger.push_back(first, 8, 5).is_ok());
    assert!(ledger.push_back(first, 7, 13).is_ok());
    assert!(
        ledger
            .iter_owner(7, first)
            .copied()
            .eq([1, 4, 10, 11, 12, 13])
    );
    for (owner, value) in [(7, 1), (8, 2), (7, 4), (7, 10), (7, 11)] {
        assert_eq!(ledger.pop_front(first, owner), Some(value));
    }
    reserve(&mut ledger, [(0, 7)], None::<[(u32, [u32; 2]); 1]>);
    assert!(ledger.iter_owner(7, first).copied().eq([12, 13]));
    assert_eq!((ledger.lane_len(first), ledger.available()), (3, SLOTS - 4));
    for (owner, value) in [(7, 12), (8, 5), (7, 13)] {
        assert_eq!(ledger.pop_front(first, owner), Some(value));
    }
    assert_eq!(ledger.pop_front(second, 7), Some(3));
    assert!(ledger.is_empty());
    assert_eq!(ledger.available(), SLOTS);
}
