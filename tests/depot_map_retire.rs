pub mod common;
use o3::depot::capacity::Full;

use std::{cell::Cell, num::NonZero};

use common::alloc::system::Tracker;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn resident_rounds_bounds() {
    use common::depot::map::ResidentHash;
    use o3::{
        base::num::bounded,
        depot::map::{Entry, Plan, keyed::spool::sparse},
    };

    type Id = bounded::U64<0, { u64::MAX >> 2 }>;
    let hash = Cell::new(u64::MAX);
    for (records, bytes) in [
        (0, 0),
        (1, 32),
        (3, 104),
        (4, 128),
        (5, 184),
        (2048, 65_536),
    ] {
        let plan = Plan::counts([
            bounded::raw::U32::<0, 2048>::new(records).expect("bounded record count")
        ]);
        let ((), [allocs, used, frees, freed]) = Tracker::measure(|| {
            let mut table = sparse::Table::<_, _, 1>::try_new(plan, ResidentHash(&hash))
                .expect("small resident table");
            assert_eq!(table.available(), records as usize);
            for slot in 0..records {
                let entry = table.entry(Id::mask(u64::from(slot)));
                assert!(matches!(&entry, Ok(Entry::Vacant(_))));
                if let Ok(Entry::Vacant(entry)) = entry {
                    entry.insert([slot; 3]);
                }
            }
            assert!(matches!(
                table.entry(Id::mask(u64::from(records))),
                Err(Full)
            ));
            if records == 3 {
                let Ok(Entry::Occupied(first)) = table.entry(Id::mask(0)) else {
                    unreachable!("occupied")
                };
                assert_eq!(first.remove(), [0; 3]);
                let Ok(Entry::Occupied(last)) = table.entry(Id::mask(2)) else {
                    unreachable!("occupied")
                };
                assert_eq!(last.get(), &[2; 3]);
            }
        });
        assert_eq!([allocs, frees], [2 * usize::from(records != 0); 2]);
        assert_eq!([used, freed], [bytes; 2]);
    }
}

#[test]
fn resident_keeps_records() {
    use common::{Counted, depot::map::ResidentHash};
    use o3::{
        base::{cell::region, num::bounded},
        depot::map::{
            Entry, Plan,
            keyed::{
                Grip,
                spool::{scope::Scope, sparse},
            },
        },
    };

    let drops = [const { Cell::new(Some(0)) }; 3];
    let hash = Cell::new(0);
    let plan = Plan::counts([bounded::raw::U32::<0, 2>::exact::<2>()]);
    let mut table =
        sparse::Table::<_, _, 1>::try_new(plan, ResidentHash(&hash)).expect("two records");
    let first = bounded::U64::<0, { u64::MAX >> 2 }>::new(1).expect("first id");
    let second = bounded::U64::<0, { u64::MAX >> 2 }>::new(2).expect("second id");
    let stale = Grip::<1>::from_raw(NonZero::<u64>::MIN).expect("initial coordinate");
    let (removed, retained) = region::Seed::scope(&mut table, |seed, table| {
        let mut scope = Scope::new(table, seed);
        let Ok(Entry::Vacant(entry)) = scope.entry(first) else {
            unreachable!("unpublished");
        };
        drop(entry.insert((0, Counted(&drops[0]))).remove());
        assert_eq!(drops[0].get(), Some(1));
        assert!(matches!(scope.entry(first), Ok(Entry::Vacant(_))));
        let Ok(Entry::Vacant(entry)) = scope.entry(first) else {
            unreachable!("reuse");
        };
        let (lease, fresh) = entry.insert((1, Counted(&drops[1]))).publish();
        let removed = scope.key(&lease);
        assert_eq!(removed.raw().get(), (1 << 32) | 1);
        assert!(scope.exact(stale, first).is_none());
        let Ok(Entry::Vacant(entry)) = scope.entry(second) else {
            unreachable!("remaining");
        };
        let (retained, _) = entry.insert((2, Counted(&drops[2]))).publish();
        let again = scope.exact(removed, first).expect("published entry");
        assert_eq!(scope.key(&again), removed);
        scope.get_mut(&lease).0 = 7;
        assert_eq!(scope.get_mut(&again).0, 7);
        let Ok(Entry::Occupied(existing)) = scope.entry(first) else {
            unreachable!("occupied");
        };
        assert_eq!(scope.key(&existing), removed);
        assert_eq!(scope.get_mut(&existing).0, 7);
        let kept = scope.key(&retained);
        hash.set(3);
        let mut retired = scope.retire();
        drop(retired.occupied(fresh).remove());
        (removed, kept)
    });
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1), Some(1), Some(0)]);
    assert!(table.get(stale).is_none());
    assert!(table.get(removed).is_none());
    assert_eq!(table.available(), 0);
    assert!(matches!(table.entry(first), Err(Full)));
    let owner = table
        .exact(retained, first)
        .err()
        .expect("identity rejected");
    assert_eq!(
        owner
            .exact(retained, second)
            .map_err(|_| (retained, second))
            .expect("owner retained")
            .get()
            .0,
        2
    );
    drop(table);
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 3]);
}
