pub mod common;

use common::{
    alloc::system::Tracker,
    depot::set::{Key, claim},
};
use o3::alloc;
use o3::depot::{
    Bounds,
    array::Vacancy,
    capacity,
    index::{
        self, Domain, Ordinal,
        bitmap::Fill,
        set::{self, Entry, Id, State},
    },
    raw,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn projects_retained_rows() {
    let domain = Domain::<(), u16>::try_new(65).expect("domain");
    let source = State::<(), u16, 2>::try_new(domain, [Fill::Empty, Fill::Full]).expect("source");
    let other = State::<(), u16, 2>::try_new(domain, [Fill::Empty; 2]).expect("other");
    for ordinal in [0, 64] {
        let key = Ordinal::new(ordinal);
        // SAFETY: both admitted ordinals belong to this exact initialized 65-row source.
        let proof = unsafe { raw::Proof::<_, index::Initialized<()>>::initialized((&source, key)) };
        let row = raw::Project::project(proof);
        assert_eq!(row.index().raw(), ordinal);
        row.set(Id::at::<0>());
        row.clear(Id::at::<1>());
        assert!(source.contains(Id::at::<0>(), key));
        assert!(!source.contains(Id::at::<1>(), key));
    }
    assert!(other.is_empty(Id::at::<0>()));
    assert!(other.is_empty(Id::at::<1>()));
}

#[test]
fn planes_are_independent() {
    let domain = Domain::<claim::Key<'static>, u16>::try_new(257).expect("fixture capacity");
    let (result, counts) = Tracker::measure(|| State::try_new(domain, [Fill::Full; 5]));
    let mut sets = result.expect("the five 257-key planes must allocate");
    assert_eq!(counts[0], 1);
    let row = sets.try_entry(Ordinal::new(256)).expect("last row");
    sets.clear();
    for id in [
        Id::at::<0>(),
        Id::at::<1>(),
        Id::at::<2>(),
        Id::at::<3>(),
        Id::at::<4>(),
    ] {
        assert!(sets.is_empty(id));
    }
    for id in [Id::at::<0>(), Id::at::<1>()] {
        row.set(id);
        assert!(!sets.is_empty(id));
    }
    Tracker::assert_idle(|| {
        for restore in [true, false] {
            assert!(!sets.is_empty(Id::at::<0>()));
            let claim = Entry::take_front(&mut sets, Id::at::<0>()).expect("member");
            assert_eq!(claim.index().raw(), 256);
            if restore {
                claim.restore();
            }
        }
    });
    assert!(sets.is_empty(Id::at::<0>()));
    let entry = sets
        .take_from(Id::at::<1>(), Ordinal::new(0))
        .expect("independent plane");
    assert_eq!(entry.index().raw(), 256);
    assert!(sets.is_empty(Id::at::<1>()));
}

#[test]
fn restore_progress() {
    let plane = Id::at::<0>();
    let domain = Domain::try_new(4).expect("domain");
    let mut sets = State::<(), usize, 1>::try_new(domain, [Fill::Empty]).expect("plane");
    for index in 0..3 {
        sets.try_entry(Ordinal::new(index)).expect("row").set(plane);
    }
    for expected in [0, 1] {
        let claim = Entry::take_front(&mut sets, plane).expect("front");
        assert_eq!(claim.index().raw(), expected);
        if expected == 0 {
            claim.restore();
            assert!(!sets.is_empty(plane));
        }
    }
    for expected in [2, 0] {
        let claim = sets.take_from(plane, Ordinal::new(2)).expect("member");
        assert_eq!(claim.index().raw(), expected);
    }
    for index in [0, 3] {
        sets.try_entry(Ordinal::new(index))
            .expect("member")
            .set(plane);
    }
    sets.take_from(plane, Ordinal::new(3))
        .expect("last")
        .restore();
    let first = Entry::take_front(&sets, plane).expect("wrapped");
    assert_eq!(first.index().raw(), 0);
    first.restore();
    let next = Entry::take_front(&sets, plane).expect("advanced");
    assert_eq!(next.index().raw(), 3);
}

#[test]
fn transfers_membership() {
    let domain = Domain::<claim::Key<'static>, u16>::try_new(257).expect("domain");
    let [a, b] = [Id::<2>::at::<0>(), Id::at::<1>()];
    let (result, counts) = Tracker::measure(|| State::try_disjoint(domain, b));
    let sets = result.expect("planes");
    assert_eq!(counts, [1, 112, 0, 0]);
    Tracker::assert_idle(|| {
        for (source, target) in [(b, a), (a, b)] {
            for expected in 0..257 {
                let member = Entry::take_front(&sets, source).expect("member");
                assert_eq!(member.index().raw(), expected);
                member.insert(target);
            }
            assert!(sets.is_empty(source));
            assert!(!sets.is_empty(target));
        }
    });
}

#[test]
fn rejects_unbounded() {
    for capacity in [0, 1, 63, 64, 65, 257] {
        let domain = Domain::<(), u16>::try_new(capacity).expect("domain");
        let planes = State::try_new(domain, [Fill::Empty; 3]).expect("planes");
        for index in [capacity, u16::MAX as usize] {
            let error = planes
                .try_entry(Ordinal::new(index as u16))
                .err()
                .expect("outside domain");
            assert_eq!(error, Bounds { index, capacity });
        }
        for plane in [Id::at::<0>(), Id::at::<1>(), Id::at::<2>()] {
            assert!(planes.is_empty(plane));
        }
    }
}

#[test]
fn retains_rows() {
    let domain = Domain::<(), u16>::try_new(65).expect("domain");
    let planes = State::try_new(domain, [Fill::Empty; 3]).expect("planes");
    let entry = planes
        .try_entry(Ordinal::new(64))
        .expect("last bounded row");
    let [a, b, c] = [Id::at::<0>(), Id::at::<1>(), Id::at::<2>()];
    Tracker::assert_idle(|| {
        entry.set(a);
        entry.set(b);
        entry.clear(a);
        entry.set(c);
        entry.clear(b);
        entry.clear(c);
        entry.set(c);
        let taken = planes.take_from(c, Ordinal::new(64)).expect("member");
        assert_eq!(taken.index().raw(), 64);
        let row = taken.into_entry();
        assert_eq!(row.index().raw(), 64);
        row.set(a);
        row.clear(a);
        row.set(b);
    });
    assert!(planes.is_empty(a) && planes.is_empty(c));
    let taken = planes.take_from(b, Ordinal::new(0)).expect("moved");
    assert_eq!(taken.index().raw(), 64);
}

#[test]
fn matches_partition() {
    let ids = [Id::<3>::at::<0>(), Id::at::<1>(), Id::at::<2>()];
    let steps = common::Cases::try_read()
        .expect("O3_TEST_CASES")
        .limit(5000);
    for capacity in [0, 1, 63, 64, 65, 4097] {
        let domain = Domain::<(), u16>::try_new(capacity).expect("domain");
        let pool = State::try_disjoint(domain, ids[0]).expect("pool");
        let mut model = vec![0; capacity];
        Tracker::assert_idle(|| {
            for step in 0..steps {
                let source = step % 3;
                let start = (step * 811 + 31) % 65536;
                let found = pool.take_from(ids[source], Ordinal::new(start as u16));
                let expected = (0..capacity)
                    .map(|offset| (start + offset) % capacity)
                    .find(|&index| model[index] == source);
                if let Some(removed) = found {
                    let index = removed.index().raw() as usize;
                    assert_eq!(Some(index), expected);
                    let target = (source + 1 + step % 2) % 3;
                    model[index] = target;
                    removed.insert(ids[target]);
                } else {
                    assert!(expected.is_none());
                }
            }
        });
        for (plane, id) in ids.into_iter().enumerate() {
            for index in (0..capacity).filter(|&index| model[index] == plane) {
                let removed = pool.take_from(id, Ordinal::new(0)).expect("modeled member");
                assert_eq!(removed.index().raw() as usize, index);
            }
            assert!(pool.is_empty(id));
        }
    }
}

#[test]
fn keeps_unique() {
    let domain = Domain::<(), u16>::try_new(2).expect("domain");
    let [a, b] = [Id::<2>::at::<0>(), Id::at::<1>()];
    let pool = State::try_disjoint(domain, a).expect("pool");
    let first = Entry::take_front(&pool, a).expect("first");
    let second = Entry::take_front(&pool, a).expect("second");
    assert_ne!(first.index().raw(), second.index().raw());
    for id in [a, b] {
        assert!(Entry::take_front(&pool, id).is_none());
    }
    second.insert(b);
    first.insert(b);
    for expected in 0..2 {
        let member = Entry::take_front(&pool, b).expect("returned");
        assert_eq!(member.index().raw(), expected);
    }
    assert!(pool.is_empty(b));
}

#[test]
fn domain_bound() {
    let domain = Domain::<(), u8>::try_new(256).expect("complete u8 domain");
    let sets = State::<(), u8, 1>::try_new(domain, [Fill::Full]).expect("full plane");
    let entry = sets
        .take_from(Id::at::<0>(), Ordinal::new(255))
        .expect("last member");
    assert_eq!(entry.index().raw(), 255);
    assert!(Domain::<(), u8>::try_new(257).is_err());
    const FULL: Result<Domain<(), u16>, capacity::Error> = Domain::try_new(1 << 16);
    assert_eq!(FULL.expect("complete u16 domain").capacity(), 1 << 16);
    assert_eq!(
        Domain::<(), u8>::try_new(0)
            .expect("empty domain")
            .capacity(),
        0
    );
    let error = Domain::<(), u16>::try_new((1 << 16) + 1)
        .err()
        .expect("outside the last index");
    assert_eq!(error.requested(), (1 << 16) + 1);
    if usize::MAX > u32::MAX as usize {
        assert_eq!(
            Domain::<(), usize>::try_new(usize::MAX)
                .err()
                .expect("outside the count domain")
                .requested(),
            usize::MAX
        );
    }
}

#[test]
fn transfers_round_robin() {
    let [a, b] = [Id::<2>::at::<0>(), Id::at::<1>()];
    for (capacity, members) in [(65, &[64][..]), (130, &[3, 65, 129])] {
        let domain = Domain::<Key, u16>::try_new(capacity).expect("domain");
        let pool = State::try_disjoint(domain, a).expect("pool");
        Tracker::assert_idle(|| {
            for &index in members {
                let row = Ordinal::new(index);
                let removed = pool.take_from(a, row).expect("member");
                assert!(!pool.contains(a, row));
                removed.insert(b);
                assert!(pool.contains(b, row));
            }
            assert!(!pool.contains(b, Ordinal::new(capacity as u16)));
            if capacity == 65 {
                let member = Entry::take_front(&pool, b).expect("last");
                assert_eq!(member.index().raw(), 64);
            } else {
                for (start, expected) in [(64, 65), (100, 129), (100, 3)] {
                    let member = pool.take_from(b, Ordinal::new(start)).expect("moved");
                    assert_eq!(member.index().raw(), expected);
                }
            }
            assert!(pool.is_empty(b));
        });
    }
}

#[test]
fn full_dense_words() {
    let id = Id::<1>::at::<0>();
    let domain = Domain::<(), u16>::try_new(130).expect("domain");
    let set = State::try_disjoint(domain, id).expect("pool");
    let start = Ordinal::new(129);
    let last = set.take_from(id, start).expect("last");
    let first = set.take_from(id, start).expect("wrapped");
    assert_eq!((last.index().raw(), first.index().raw()), (129, 0));
    first.restore();
    last.restore();
    let last = set.take_from(id, start).expect("restored");
    assert_eq!(last.index().raw(), 129);
}

#[test]
fn projects_fixed_slot() {
    let active = Id::at::<0>();
    let free = Id::at::<1>();
    assert!(matches!(
        State::<Key, u8, 2, set::Fixed<257>>::try_fixed(free),
        Err(alloc::Error::Overflow)
    ));
    let pool = State::<Key, u16, 2, set::Fixed<257>>::try_fixed(free).expect("pool");
    let mut slots = [0; 257];
    let last = pool.take_from(free, Ordinal::new(256)).expect("last row");
    *Vacancy::from_entry(&last).get_mut(&mut slots) = 7;
    last.insert(active);
    let row = Entry::take_front(&pool, active).expect("transferred row");
    assert_eq!(*Vacancy::from_entry(&row).get(&slots), 7);
    assert_eq!(slots[256], 7);
}
