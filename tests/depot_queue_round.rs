pub mod common;

use std::{cell, collections::VecDeque, mem::forget};

use common::{
    Counted,
    depot::model::{CAPACITY, Random, STEPS},
};
use o3::{
    base::num::bounded,
    depot::{
        arena::slab::key,
        capacity,
        queue::round::{set, values},
        raw::Proof,
    },
};

#[test]
fn consumes_membership() {
    let count = capacity::Count::new(3);
    let mut owner = set::Set::<u32>::try_new(count).expect("allocate residents");
    for (value, entry) in owner.entries().enumerate() {
        let set::Entry::Vacant(entry) = entry else {
            panic!("fresh resident");
        };
        let ready = entry.insert(value as u32).insert();
        let idle = ready.remove();
        assert_eq!(*idle.get(), value as u32);
        idle.insert();
    }
    assert_eq!(owner.len(), count);
    let first = owner.turn().expect("first turn");
    assert_eq!(*first.advance(), 0);
    let second = owner.turn().expect("second turn");
    assert_eq!(*second.get(), 1);
    let (key, index) = {
        let idle = second.remove();
        (idle.key(), idle.index())
    };
    let idle = set::Occupied::from_live(unsafe { Proof::initialized((&mut owner, index)) });
    assert_eq!(idle.key(), key);
    idle.discard();
    let third = owner.turn().expect("third turn");
    assert_eq!(*third.advance(), 2);
    for expected in [0, 2] {
        let head = owner.turn().expect("remaining turn");
        assert_eq!(*head.get(), expected);
        head.remove().discard();
    }
    assert!(owner.turn().is_none());
    assert!(owner.is_empty());
}

#[test]
fn matches_model() {
    let count = capacity::Count::new(CAPACITY as u32);
    let mut owner = set::Set::<u32>::try_new(count).expect("allocate model residents");
    let mut keys = Vec::with_capacity(CAPACITY);
    for (index, entry) in owner.entries().enumerate() {
        let set::Entry::Vacant(entry) = entry else {
            panic!("fresh physical slot");
        };
        keys.push(entry.insert(index as u32).key());
    }
    let mut model = VecDeque::new();
    let mut rng = Random::<u64, 7, 9, 8>::try_new(0xa076_1d64_78bd_642f_u64).expect("shifts");
    let cases = common::Cases::try_read().expect("O3_TEST_CASES");
    for _ in 0..cases.limit(STEPS) {
        let random = rng.advance();
        let index = (random % CAPACITY as u64) as usize;
        let key = keys[index];
        let action = (random >> 16) % 5;
        if action == 4 {
            let expected = model.pop_front();
            if let Some(index) = expected {
                model.push_back(index);
            }
            assert_eq!(owner.turn().map(|head| *head.advance() as usize), expected);
            continue;
        }
        let entry = set::Set::try_entry(unsafe { Proof::physical(&mut owner, key) })
            .expect("slab key must retain its original slot observation");
        match entry.state() {
            set::State::Idle(entry) => {
                assert!(!model.contains(&index));
                if action < 2 {
                    entry.insert();
                    model.push_back(index);
                }
            }
            set::State::Ready(_) if action < 2 => assert!(model.contains(&index)),
            set::State::Ready(entry) => {
                let position = model
                    .iter()
                    .position(|value| *value == index)
                    .expect("linked model resident");
                assert_eq!(model.remove(position), Some(index));
                if action == 3 {
                    entry.requeue();
                    model.push_back(index);
                } else {
                    entry.remove();
                }
            }
        }
    }
}

#[test]
fn reuse_keeps_membership() {
    let count = capacity::Count::new(1);
    let old_drop = cell::Cell::new(Some(0));
    let new_drop = cell::Cell::new(Some(0));
    let mut owner = set::Set::<_, (), 2>::try_new(count).expect("one resident");
    let Some(set::Entry::Vacant(slot)) = owner.entries().next() else {
        panic!("first slot");
    };
    let old = slot.insert(Counted(&old_drop)).insert().key();
    assert!(matches!(
        owner.entries().next(),
        Some(set::Entry::Occupied(_))
    ));
    assert_eq!(owner.entries().count(), 1);

    let entry =
        set::Set::try_entry(unsafe { Proof::physical(&mut owner, old) }).expect("first generation");
    let admitted = entry
        .try_reuse()
        .map_err(|entry| entry.key())
        .expect("successor");
    forget(admitted);
    let entry = set::Set::try_entry(unsafe { Proof::physical(&mut owner, old) })
        .expect("abandoned admitted preserves identity");
    let reuse = entry
        .try_reuse()
        .map_err(|entry| entry.key())
        .expect("successor");
    assert_eq!(reuse.key(), old);
    let (last, prior) = reuse.replace(Counted(&new_drop));
    let key = last.key();
    assert_eq!(key.index(), old.index());
    assert_eq!(key.generation().get(), 2);
    assert_eq!(old_drop.get(), Some(0));
    drop(prior);
    let retained = last
        .try_reuse()
        .err()
        .expect("terminal generation returns its owner");
    assert_eq!(retained.key(), key);
    drop(retained);
    assert!(
        matches!(set::Set::try_entry(unsafe { Proof::physical(&mut owner, old) }), Err((rejected, key::Observation::Generation { actual }))
        if rejected == old && actual == key.generation())
    );
    let head = owner.turn().expect("replacement stays scheduled");
    assert_eq!(head.key(), key);
    head.remove().discard();
    assert_eq!(owner.entries().count(), 0);
    assert!(
        matches!(set::Set::try_entry(unsafe { Proof::physical(&mut owner, key) }), Err((rejected, key::Observation::Retired { actual, retired: () }))
        if rejected == key && actual == key.generation())
    );
    assert_eq!((old_drop.get(), new_drop.get()), (Some(1), Some(1)));
}

#[test]
fn keeps_disjoint_members() {
    let count = capacity::Count::new(3);
    let mut owner = set::Set::<u32>::try_new(count).expect("joint owner");
    {
        let mut entries = owner.entries().enumerate().map(|(index, entry)| {
            let set::Entry::Vacant(entry) = entry else {
                panic!("fresh resident");
            };
            entry.insert(index as u32 + 1)
        });
        let first = entries.next().expect("first resident").insert();
        let second = entries.next().expect("second resident").insert();
        let third = entries.next().expect("third resident");
        first.remove().discard();
        let third = third.insert();
        second.requeue();
        *third.remove().insert().into_mut() = 30;
    }
    let Some(set::Entry::Vacant(first)) = owner.entries().next() else {
        panic!("released first slot");
    };
    first.insert(1);
    assert!(owner.values().copied().eq([1, 2, 30]));
    for expected in [2, 30] {
        assert_eq!(owner.turn().map(|head| *head.advance()), Some(expected));
    }
}

#[test]
fn matches_striped_lanes() {
    const LANES: usize = 11;
    const GROUPS: usize = 3;
    type Lane = bounded::raw::U32<0, 10>;

    let queue = values::Values::<usize, GROUPS, LANES>::try_fixed(CAPACITY)
        .expect("the striped lane model must allocate");
    let mut model = vec![VecDeque::new(); LANES];
    let mut used = [None; CAPACITY];
    let mut random = Random::<u64, 7, 9, 8>::try_new(0x94d0_49bb_1331_11eb).expect("shifts");

    let cases = common::Cases::try_read().expect("O3_TEST_CASES");
    for _ in 0..cases.limit(STEPS) {
        let bits = random.advance();
        let index = bits as usize % CAPACITY;
        let track = (bits >> 8) as usize % LANES;
        let admitted = Lane::from_usize(track).expect("lane");
        let lane = queue.lane(admitted);

        match (bits >> 16) % 6 {
            0 | 1 if used[index].is_none() => {
                let slot = queue.try_slot(index).expect("resident");
                slot.write(index);
                let place = slot.lane(admitted);
                values::Snapshot::insert(unsafe { Proof::initialized(&place) });
                model[track].push_back(index);
                used[index] = Some(track);
            }
            2 => {
                let actual = lane.pop_front();
                let want = model[track].pop_front();
                assert_eq!(actual, want);
                if let Some(index) = want {
                    used[index] = None;
                }
            }
            3 => {
                if let Some(owner) = used[index].take() {
                    let gone = queue.try_slot(index).expect("resident").take();
                    let pos = (model[owner].iter().position(|item| *item == index))
                        .expect("an occupied striped entry is in its lane model");
                    assert_eq!(model[owner].remove(pos), gone);
                }
            }
            _ => {}
        }

        for (lane, values) in model.iter().enumerate() {
            let lane = queue.lane(Lane::from_usize(lane).expect("lane"));
            assert_eq!(lane.front(), values.front().copied());
        }
        for (index, lane) in used.iter().enumerate() {
            assert_eq!(
                queue.try_slot(index).expect("resident").get(),
                lane.map(|_| index)
            );
        }
    }
    for (track, mut values) in model.into_iter().enumerate() {
        let lane = queue.lane(Lane::from_usize(track).expect("lane"));
        while let Some(want) = values.pop_front() {
            assert_eq!(lane.pop_front(), Some(want));
        }
        assert_eq!(lane.pop_front(), None);
    }
}

#[test]
fn ranked_membership() {
    use o3::depot::{
        self,
        queue::{links, round},
    };
    use std::num::NonZero;

    type Item<'a> = (u8, Counted<&'a cell::Cell<Option<usize>>>);
    type Row<'a> = depot::raw::Node<Item<'a>>;
    type Plan<P> = round::Plan<P, { size_of::<Row<'_>>() }, { align_of::<Row<'_>>() }>;

    let count = NonZero::new(4).expect("slots");
    let ranks = NonZero::new(66).expect("ranks");
    let full = Plan::<round::Dual>::try_new::<Item>(count, ranks).expect("layout");
    let ring = Plan::<round::Rotation>::try_new::<Item>(count, ranks).expect("cycle");
    let rank = Plan::<round::Priority>::try_new::<Item>(count, ranks).expect("ranks");
    assert!(ring.size() < rank.size() && rank.size() < full.size());
    let drops = cell::Cell::new(Some(0));
    let fresh = ring.try_allocate(()).expect("ring");
    let start = fresh.next().continue_value().expect("slot");
    drop(start.insert((0u8, Counted(&drops))).next());
    assert_eq!(drops.get(), Some(1));

    let mut fill = full.try_allocate(()).expect("owner");
    for value in 0..4u8 {
        let slot = fill.next().continue_value().expect("next row");
        fill = slot.insert((value, Counted(&drops)));
    }
    let table = fill.next().break_value().expect("four rows installed");
    let mut rows = links::Index::positions(0..5).map(|index| table.entry(index));
    let a = rows.next().flatten().expect("a");
    let b = rows.next().flatten().expect("b");
    let c = rows.next().flatten().expect("c");
    let d = rows.next().flatten().expect("d");
    assert!(rows.next().flatten().is_none());
    assert!(table.pick(false).is_none() && table.pick(true).is_none());
    a.insert(0);
    assert!(
        table
            .pick(true)
            .expect("single")
            .remaining()
            .next()
            .is_none()
    );
    b.insert(0);
    c.insert(64);
    d.insert(usize::MAX);
    let head = table.pick(false).expect("minimum");
    assert_eq!(head.row().0, 1);
    assert!(head.remaining().map(|item| item.row().0).eq([0, 2, 3]));
    assert!(b.remaining().next().is_none());
    for _ in 0..2 {
        a.reweight(0);
    }
    assert_eq!(table.pick(false).expect("tie").row().0, 0);
    a.reweight(usize::MAX);
    b.remove();
    head.remove();
    head.reweight(0);
    assert_eq!(table.pick(false).expect("handoff").row().0, 2);
    c.remove();
    assert_eq!(table.pick(false).expect("clamp").row().0, 0);
    b.insert(0);
    c.insert(1);
    let picked = table.pick(true).expect("cycle");
    assert_eq!(picked.row().0, 0);
    let mut cursor = picked.remaining();
    let later = cursor.next().expect("second");
    assert_eq!(later.row().0, 3);
    later.remove();
    assert!(cursor.map(|item| item.row().0).eq([1, 2]));
    let prior = table.pick(false).expect("rank");
    let mut rest = prior.remaining();
    c.remove();
    assert!(rest.next().is_none());
    b.remove();
    b.insert(1);
    prior.reweight(64);
    assert_eq!(table.pick(false).expect("new rank").row().0, 1);
    let first = table.pick(true).expect("first");
    first.remove();
    assert_eq!(table.pick(true).expect("retry").row().0, 1);

    a.notify();
    b.notify();
    a.notify();
    let wait = table.pending().expect("pending");
    wait.finish(true);
    wait.finish(false);
    assert_eq!(table.pending().expect("rotated").row().0, 1);
    b.cancel();
    table.pending().expect("sole").finish(false);
    assert!(!table.has_pending());
    drop(table);
    assert_eq!(drops.get(), Some(5));
}
