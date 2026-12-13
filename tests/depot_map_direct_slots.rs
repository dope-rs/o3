pub mod common;

use std::{cell::Cell, iter, mem};

use common::{
    Counted,
    alloc::system::Tracker,
    depot::{map::Select, model::Lcg},
};
use o3::depot::{
    arena::slab::key::{Generation, Handle, Parts},
    map::{
        Plan,
        keyed::exact::{Refusal, Table},
    },
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn held_generation() {
    let mut slots = Table::<Handle<(), 2>, u8>::try_new(Plan::fixed::<1>()).expect("table");
    let epoch = Generation::MIN.checked_add(1).expect("generation");
    let stored = Handle::from_parts(Parts::new(0, epoch));
    let key = Handle::from_parts(Parts::new(0, Generation::MIN));
    slots
        .entry(stored)
        .ok()
        .and_then(Select::vacant)
        .expect("vacant slot")
        .insert(7);
    assert_eq!(slots.entry(key).err(), Some(Refusal::Held { key, stored }));
    assert_eq!(slots.get(stored), Some(&7));
}

#[test]
fn keeps_allocation_bounds() {
    let bytes = 257 * 2 * mem::size_of::<u64>();
    let (slots, counts) = Tracker::measure(|| Table::<Handle, u64>::try_new(Plan::fixed::<257>()));
    assert_eq!(counts, [1, bytes, 0, 0]);
    let mut slots = slots.expect("table");
    assert_eq!(mem::size_of_val(&slots), 2 * mem::size_of::<usize>());

    let first = Handle::from_parts(Parts::new(0, Generation::MIN));
    let last = Handle::from_parts(Parts::new(256, Generation::MIN));
    Tracker::assert_idle(|| {
        for (key, value) in [(first, 3), (last, 7)] {
            slots
                .entry(key)
                .ok()
                .and_then(Select::vacant)
                .expect("vacant slot")
                .insert(value);
        }
        assert_eq!(slots.get(last), Some(&7));
        *slots.occupied(last).expect("last slot").detach() += 1;
        assert_eq!(
            slots.occupied(first).expect("occupied slot").into_inner(),
            3
        );
    });

    let ((), counts) = Tracker::measure(move || {
        assert_eq!(slots.len(), 1);
        assert_eq!(slots.get(last), Some(&8));
    });
    assert_eq!(counts, [0, 0, 1, bytes]);

    Tracker::assert_idle(|| {
        let empty = Table::<Handle, u64>::try_new(Plan::fixed::<0>()).expect("empty table");
        assert!(empty.is_empty());
        assert_eq!(empty.limit(), 0);
    });
}

#[test]
fn drops_each_value_once() {
    let drops = Cell::new(Some(0));
    {
        let mut slots = (Table::<Handle, _>::try_new(Plan::fixed::<2>()))
            .expect("the two-entry counted table must allocate");
        let epoch = Generation::MIN.checked_add(8).expect("fixture epoch");
        let first = Handle::from_parts(Parts::new(0, epoch));
        let second = Handle::from_parts(Parts::new(1, Generation::MIN));
        for key in [first, second] {
            slots
                .entry(key)
                .ok()
                .and_then(Select::vacant)
                .expect("vacant slot")
                .insert(Counted(&drops));
        }
        Tracker::assert_idle(|| {
            let mut vacant = slots.occupied(first).expect("first slot").into_uninit();
            assert_eq!(vacant.key(), first);
            let value = unsafe { vacant.get_mut().assume_init_read() };
            assert_eq!(drops.get(), Some(0));
            vacant.insert(value);
        });
        assert_eq!(slots.len(), 2);
        {
            let removed = slots.occupied(first).expect("counted").into_inner();
            assert_eq!(drops.get(), Some(0));
            assert!(std::ptr::eq(removed.0, &drops));
            assert!(slots.get(first).is_none());
            assert!(slots.get(second).is_some());
        }
        assert_eq!(drops.get(), Some(1));
        slots.clear();
        slots.clear();
        assert_eq!(drops.get(), Some(2));
        assert!(slots.is_empty());
        slots
            .entry(first)
            .ok()
            .and_then(Select::vacant)
            .expect("the selected slot must be vacant")
            .insert(Counted(&drops));
        assert_eq!(slots.len(), 1);
    }
    assert_eq!(drops.get(), Some(3));
}

#[test]
fn matches_churn_model() {
    const CAPACITY: usize = 31;
    const OPERATIONS: usize = 50_000;
    let mut slots = (Table::<Handle, _>::try_new(Plan::fixed::<CAPACITY>()))
        .expect("the churn-model direct table must allocate");
    let mut model = vec![None; CAPACITY];
    let mut rng = Lcg::<1_442_695_040_888_963_407>::new(0x243f_6a88_85a3_08d3_u64);

    for turn in 0..OPERATIONS {
        let random = rng.advance();
        let index = (random as usize >> 9) % (CAPACITY + 4);
        let epoch = ((random >> 32) as u32 % 19) + 1;
        let key = Handle::from_parts(Parts::new(
            u32::try_from(index).expect("fixture index"),
            Generation::MIN
                .checked_add(epoch - 1)
                .expect("fixture epoch"),
        ));
        let value = random.rotate_left(23);

        match random % 6 {
            0 => {
                if index < CAPACITY && model[index].is_none() {
                    slots
                        .entry(key)
                        .ok()
                        .and_then(Select::vacant)
                        .expect("the selected slot must be vacant")
                        .insert(value);
                    model[index] = Some((key, value));
                    assert_eq!(slots.get(key), Some(&value));
                }
            }
            1 | 5 => {
                let expected = model.get(index).and_then(|entry| match entry {
                    Some((current, value)) if *current == key => Some(value),
                    _ => None,
                });
                assert_eq!(slots.get(key), expected);
            }
            action @ (2 | 3) => {
                let expected = model.get_mut(index).and_then(|slot| {
                    let (current, value) = slot.as_mut()?;
                    if *current != key {
                        return None;
                    }
                    let updated = value.wrapping_add(turn as u64);
                    if action == 3 {
                        *slot = None;
                    } else {
                        *value = updated;
                    }
                    Some(updated)
                });
                let actual = slots
                    .entry(key)
                    .ok()
                    .and_then(Select::occupied)
                    .map(|entry| entry.into_inner().wrapping_add(turn as u64));
                if action == 2
                    && let Some(updated) = actual
                {
                    slots
                        .entry(key)
                        .ok()
                        .and_then(Select::vacant)
                        .expect("the removed slot must be vacant")
                        .insert(updated);
                }
                assert_eq!(actual, expected);
            }
            4 => {
                let expected = model
                    .get(index)
                    .and_then(|entry| entry.as_ref().map(|entry| entry.0));
                assert!(slots.scan(iter::once(index)).map(|entry| entry.key()) == expected);
            }
            _ => unreachable!("action"),
        }

        assert_eq!(
            slots.len(),
            model.iter().filter(|entry| entry.is_some()).count()
        );
    }

    let keys = (0..CAPACITY).map(|index| slots.scan(iter::once(index)).map(|entry| entry.key()));
    assert!(keys.eq(model.iter().map(|slot| slot.map(|entry| entry.0))));
    let values = model.iter().flatten().map(|(_, value)| value);
    assert!(slots.values().eq(values));
}
