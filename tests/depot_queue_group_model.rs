pub mod common;

use std::{array, ptr};

use common::{
    alloc::system::Tracker,
    depot::{model::Random, queue::group::Owned as _},
};
use o3::depot::{
    array::Index,
    queue::group::{self, Ledger, capacity, drain},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn cancels_reservation() {
    let capacity = capacity::Count::try_from(3).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 1>::try_new(capacity).expect("ledger allocation");
    assert!(
        (ledger.push_back(Index::at::<0>(), 7, 70)).is_ok(),
        "required fixture outcome"
    );
    Tracker::assert_idle(|| {
        let error = group::Batch::<_, 1, 3>::new(&mut ledger)
            .err()
            .expect("the batch must reject insufficient capacity");
        assert!(matches!(error, group::Error::Entries(shortage)
            if shortage.requested.get() == 3 && shortage.available == 2));
        assert!(
            group::Batch::<_, 1, 2>::new(&mut ledger).is_ok(),
            "queue group must fit its declared capacity"
        );
    });
    assert_eq!(ledger.available(), 2);
    assert!(ledger.pop_front(Index::at::<0>(), 7) == Some(70));
}

#[test]
fn models_root_changes() {
    use std::collections::VecDeque;

    let capacity = capacity::Count::try_from(32).expect("tagged capacity");
    let mut ledger = Ledger::<u64, 2>::try_new(capacity).expect("ledger allocation");
    let mut model: [VecDeque<(u64, u64)>; 2] = array::from_fn(|_| VecDeque::with_capacity(32));
    let mut rng = Random::<u64, 13, 7, 17>::try_new(0x7a31_e029_d401_a5bdu64).expect("shifts");
    for step in 0..20_000 {
        let seed = rng.advance();
        let index = (seed as usize >> 8) & 1;
        let lane = [Index::at::<0>(), Index::at::<1>()][index];
        let owner = match seed % 65 {
            0 => 0,
            bit => 1 << (bit - 1),
        };
        let free = ledger.available();
        match seed % 7 {
            0 if free >= 3 => {
                let owners = [owner, owner ^ u64::MAX, owner].map(|owner| (lane, owner));
                let (result, counts) = Tracker::activity(|| {
                    let batch = group::Batch::new(&mut ledger);
                    let batch = batch.expect("the prepared batch must be available");
                    batch.bind(owners)?.insert([step; 3], [[]; 3]);
                    Ok::<(), group::Error<2>>(())
                });
                assert!((result).is_ok(), "required fixture outcome");
                counts.assert_idle();
                model[index].extend([owner, owner ^ u64::MAX, owner].map(|key| (key, step)));
            }
            1 if free != 0 => {
                let (result, counts) = Tracker::activity(|| ledger.push_back(lane, owner, step));
                assert!((result).is_ok(), "required fixture outcome");
                counts.assert_idle();
                model[index].push_back((owner, step));
            }
            2 => {
                let expected = model[index].pop_front();
                let (taken, counts) = Tracker::activity(|| match expected {
                    Some((owner, _)) => ledger.pop_front(lane, owner),
                    None => ledger.bind_front(lane).map(|front| *front.get()),
                });
                assert_eq!(taken, expected.map(|entry| entry.1));
                counts.assert_idle();
            }
            3 => {
                let expected = model[index].front().map(|entry| entry.1);
                let ((), counts) = Tracker::activity(|| {
                    let taken = ledger.bind_front(lane).map(group::Front::take);
                    assert_eq!(taken.as_ref().map(|(value, _)| *value), expected);
                    if step & 1 == 0
                        && let Some((value, slot)) = taken
                    {
                        slot.restore(value);
                    }
                });
                if step & 1 != 0 {
                    model[index].pop_front();
                }
                counts.assert_idle();
            }
            4 => {
                let before = model[index].len();
                let mut expected = model[index]
                    .iter()
                    .filter(|entry| entry.0 == owner)
                    .map(|entry| entry.1);
                let (removed, counts) = Tracker::activity(|| {
                    let mut removed = 0;
                    if let Some(mut drain) = drain::Drain::new(&mut ledger, owner, lane) {
                        while let Some(item) = drain.next_entry() {
                            assert_eq!(Some(item.remove().into_inner()), expected.next());
                            removed += 1;
                        }
                    }
                    removed
                });
                assert_eq!(expected.next(), None);
                model[index].retain(|entry| entry.0 != owner);
                assert_eq!(removed, before - model[index].len());
                counts.assert_idle();
            }
            _ if free != 0 => {
                Tracker::assert_idle(|| {
                    assert!(
                        group::Batch::<_, 2, 1>::new(&mut ledger)
                            .and_then(|batch| batch.bind([(lane, owner)]))
                            .is_ok(),
                        "queue group must fit its declared capacity"
                    );
                });
            }
            _ => {}
        }
        for (index, lane) in [Index::at::<0>(), Index::at::<1>()].into_iter().enumerate() {
            assert_eq!(ledger.lane_len(lane), model[index].len());
            assert_eq!(
                ledger.front(lane).copied(),
                model[index].front().map(|entry| entry.1)
            );
        }
        assert_eq!(
            ledger.available(),
            32 - model.iter().map(VecDeque::len).sum::<usize>()
        );
    }
}

#[test]
fn retains_partial_drain() {
    let capacity = capacity::Count::try_from(4).expect("tagged capacity");
    let mut ledger = Ledger::<usize, 2>::try_new(capacity).expect("ledger allocation");
    for (owner, value) in [(7, 10), (8, 20), (7, 11)] {
        assert!(
            (ledger.push_back(Index::at::<0>(), owner, value)).is_ok(),
            "required fixture outcome"
        );
    }
    assert!(
        (ledger.push_back(Index::at::<1>(), 7, 99)).is_ok(),
        "required fixture outcome"
    );
    let released = Tracker::assert_idle(|| {
        let (policy, front) = ledger
            .select([(Index::at::<1>(), 17), (Index::at::<0>(), 29)])
            .expect("queued front");
        assert_eq!((policy, *front.get()), (17, 99));

        let mut drain = drain::Drain::new(&mut ledger, 7, Index::at::<0>())
            .expect("the existing owner must bind once");
        let item = drain
            .next_entry()
            .expect("the owner's first record must resolve");
        assert_eq!(*item.get(), 10);
        let pointer = ptr::from_ref(item.get());
        let value = item.remove();
        assert_eq!(ptr::from_ref(&*value), pointer);
        assert_eq!(value.into_inner(), 10);
        let item = drain
            .next_entry()
            .expect("the successor must retain its owner");
        assert_eq!(*item.get(), 11);
        pointer
    });
    assert_eq!(ledger.available(), 1);
    ledger.push_back(Index::at::<0>(), 9, 30).expect("reuse");
    assert_eq!(
        ledger.get(9, Index::at::<0>()).map(ptr::from_ref),
        Some(released)
    );
    assert!(ledger.get(7, Index::at::<0>()) == Some(&11));
    assert!(ledger.get(7, Index::at::<1>()) == Some(&99));
    {
        let mut drain = drain::Drain::new(&mut ledger, 7, Index::at::<0>()).expect("owner lane");
        assert_eq!(drain.next_entry().expect("entry").remove().into_inner(), 11);
        assert!(drain.next_entry().is_none());
    }
    assert!(ledger.pop_front(Index::at::<0>(), 8) == Some(20));
    assert_eq!(ledger.pop_front(Index::at::<0>(), 9), Some(30));
    assert!(ledger.pop_front(Index::at::<1>(), 7) == Some(99));
    assert_eq!(ledger.available(), 4);
}
