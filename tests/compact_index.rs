pub mod common;

use common::depot::{
    compact::Scan,
    map::{Query, Row, Select as _},
};
use o3::depot::{
    capacity::Full,
    map::{
        Entry, Plan,
        keyed::{Cells, inline::Table},
    },
};

#[test]
fn rejects_invalid_layouts() {
    let maximum = 1 << 30;
    Plan::new(maximum).expect("maximum");
    assert_eq!(
        Plan::new(maximum + 1).err().expect("capacity").requested(),
        maximum + 1
    );
    let start = u32::MAX as usize + 1;
    assert_eq!(
        Plan::new(start).err().expect("out of domain").requested(),
        start
    );
    assert!(Cells::over(&mut [None::<usize>; 3][..]).is_err());
}

#[test]
fn admits_payload_widths() {
    for (capacity, buckets) in [
        (1, 2),
        (256, 512),
        (257, 1024),
        (65_536, 131_072),
        (65_537, 262_144),
    ] {
        let plan = Plan::new(capacity).expect("layout");
        assert_eq!(plan.buckets(), buckets);
        let mut store = Table::<Row<usize>, _>::try_new(plan).expect("table");
        let payload = capacity - 1;
        let hash = payload as u64;
        let query = Query::new(hash, payload);
        let ready = store.entry(query).expect("room").vacant().expect("unique");
        assert_eq!(ready.insert(payload).get().value, payload);
        assert_eq!(Scan::run(&store, hash).0, [payload]);
        assert_eq!(store.remove(query).map(|r| r.key.0), Some(hash));
        assert!(store.remove(query).is_none());
    }
}

#[test]
fn shifts_wrapped_clusters() {
    let mut store = Table::<Row<usize>, _>::try_new(Plan::fixed::<28>()).expect("table");
    for payload in 0..28 {
        let hash = if payload % 3 == 0 { 31 } else { 63 };
        store
            .entry(Query::new(hash, payload))
            .expect("room")
            .vacant()
            .expect("unique")
            .insert(payload);
    }
    for payload in (0..28).step_by(2) {
        let hash = if payload % 3 == 0 { 31 } else { 63 };
        assert_eq!(
            store.remove(Query::new(hash, payload)).map(|r| r.key.0),
            Some(hash)
        );
    }
    for hash in [31, 63] {
        let expected: Vec<_> = (0..28)
            .filter(|p| p % 2 == 1 && (if p % 3 == 0 { 31 } else { 63 }) == hash)
            .collect();
        assert_eq!(Scan::run(&store, hash).0, expected);
    }
    for payload in (0..28).step_by(2) {
        store
            .entry(Query::new(95, payload))
            .expect("room")
            .vacant()
            .expect("reused")
            .insert(payload);
    }
    assert_eq!(
        Scan::run(&store, 95).0,
        (0..28).step_by(2).collect::<Vec<_>>()
    );
}

#[test]
fn searches_empty_domain() {
    for capacity in [0, 28] {
        let plan = Plan::new(capacity).expect("plan");
        let mut store = Table::<Row<usize>, _>::try_new(plan).expect("table");
        assert!(Scan::run(&store, 0).0.is_empty());
        assert!(store.remove(Query::new(0, 0)).is_none());
        match store.entry(Query::new(0, 0)) {
            Ok(Entry::Vacant(free)) => assert_eq!(free.key(), Query::new(0, 0)),
            Err(Full) => assert_eq!(capacity, 0),
            _ => panic!("missing key"),
        }
        assert_eq!(store.limit(), capacity);
    }
}

#[test]
fn retains_displaced_slots() {
    let mut store = Table::<Row<usize>, _>::try_new(Plan::fixed::<48>()).expect("table");
    let mut expected = [None; 48];
    for turn in 0..768usize {
        let payload = turn.wrapping_mul(29) % expected.len();
        if let Some(hash) = expected[payload].take() {
            assert_eq!(
                store.remove(Query::new(hash, payload)).map(|r| r.key.0),
                Some(hash)
            );
        }
        let hash = (turn as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let ready = store
            .entry(Query::new(hash, payload))
            .expect("room")
            .vacant()
            .expect("released");
        assert_eq!(ready.insert(payload).get().value, payload);
        expected[payload] = Some(hash);
        for (payload, &hash) in expected.iter().enumerate() {
            if let Some(hash) = hash {
                assert_eq!(
                    store
                        .get(Query::new(hash, payload))
                        .map(|r| (r.value, r.key.0)),
                    Some((payload, hash)),
                    "turn {turn}"
                );
            }
        }
    }
}

#[test]
fn searches_wrapped_groups() {
    for (capacity, first) in (1..32)
        .map(|n| (56, n))
        .chain([(56, 40), (257, 40), (65_537, 40)])
    {
        let home = u64::from(u32::MAX);
        let query = (2 << 57) | home;
        let plan = Plan::new(capacity).expect("plan");
        for other in [query ^ (1 << 32), (1 << 57) | home] {
            let mut store = Table::<Row<usize>, _>::try_new(plan).expect("table");
            let payloads = (capacity - 46..capacity - 1)
                .rev()
                .chain([1, 0, capacity - 1]);
            for (offset, payload) in payloads.clone().enumerate() {
                let hash = if offset < first { other } else { query };
                store
                    .entry(Query::new(hash, payload))
                    .expect("room")
                    .vacant()
                    .expect("unique")
                    .insert(payload);
            }
            let expected: Vec<_> = payloads.skip(first).collect();
            let (visited, reads) = Scan::run(&store, query);
            assert_eq!(visited, expected);
            assert_eq!(reads, 48);
            let payload = *expected.last().expect("matching records");
            let occupied = store
                .occupied(Query::new(query, payload))
                .expect("later group");
            assert_eq!(occupied.get().value, payload);
            let observed = occupied.detach() as *const Row<usize>;
            assert!(std::ptr::eq(
                observed,
                store.get(Query::new(query, payload)).expect("same owner")
            ));
            assert!(store.get(Query::new(query, capacity - 2)).is_none());
            if first == 40 && other >> 57 == query >> 57 {
                assert_eq!(
                    store.remove(Query::new(query, 1)).map(|r| r.key.0),
                    Some(query)
                );
                let rest = Scan::run(&store, query).0;
                assert!(
                    rest.into_iter()
                        .eq(expected.into_iter().filter(|&p| p != 1))
                );
            }
        }
    }
}
