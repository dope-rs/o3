pub mod common;

use std::{cell::Cell, mem, ops::ControlFlow};

use common::{Counted, alloc::system::Tracker, depot::model::Lcg};
use o3::depot::{
    arena::slab::key::{Generation, Handle, Parts},
    capacity,
    map::direct::Table,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn keeps_allocation_bounds() {
    let bytes = 257 * 2 * mem::size_of::<u64>();
    let (slots, counts) =
        Tracker::measure(|| Table::<Handle, u64>::try_new(capacity::Count::new(257)));
    assert_eq!(counts, [1, bytes, 0, 0]);
    let mut slots = slots.expect("table");
    assert_eq!(mem::size_of_val(&slots), 2 * mem::size_of::<usize>());

    let first = Handle::from_parts(Parts::new(0, Generation::MIN));
    let last = Handle::from_parts(Parts::new(256, Generation::MIN));
    let ((), counts) = Tracker::measure(|| {
        for (key, value) in [(first, 3), (last, 7)] {
            slots
                .select(key)
                .expect("admitted key")
                .continue_value()
                .expect("vacant slot")
                .insert(value);
        }
        assert_eq!(slots.get(last), Some(&7));
        *slots
            .select(last)
            .expect("admitted key")
            .break_value()
            .expect("occupied slot")
            .into_mut() += 1;
        assert_eq!(
            slots
                .select(first)
                .expect("admitted key")
                .break_value()
                .expect("occupied slot")
                .remove(),
            3
        );
    });
    assert_eq!(counts, [0; 4]);

    let ((), counts) = Tracker::measure(move || {
        assert_eq!(slots.len(), 1);
        assert_eq!(slots.get(last), Some(&8));
    });
    assert_eq!(counts, [0, 0, 1, bytes]);

    let ((), counts) = Tracker::measure(|| {
        let empty = Table::<Handle, u64>::try_new(capacity::Count::EMPTY).expect("empty table");
        assert!(empty.is_empty());
        assert_eq!(empty.capacity(), 0);
    });
    assert_eq!(counts, [0; 4]);
}

#[test]
fn retains_removed_slot() {
    let drops = Cell::new(Some(0));
    let mut slots = (Table::<Handle, _>::try_new(capacity::Count::new(2)))
        .expect("the direct table must allocate");
    let key = Handle::from_parts(Parts::new(
        0,
        Generation::MIN.checked_add(8).expect("fixture epoch"),
    ));
    slots
        .select(key)
        .ok()
        .and_then(ControlFlow::continue_value)
        .expect("the selected slot must be vacant")
        .insert(Counted(&drops));
    let ((), counts) = Tracker::measure(|| {
        let occupied = (slots.select(key).ok().and_then(ControlFlow::break_value))
            .expect("the inserted key must remain occupied");
        let (vacant, value) = occupied.take();
        assert!(vacant.key() == key);
        assert_eq!(drops.get(), Some(0));
        vacant.insert(value);
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(slots.len(), 1);
    assert!(slots.get(key).is_some());
    slots.clear();
    assert_eq!(drops.get(), Some(1));
    assert!(slots.is_empty());
}

#[test]
fn drops_each_value_once() {
    let drops = Cell::new(Some(0));
    {
        let mut slots = (Table::<Handle, _>::try_new(capacity::Count::new(2)))
            .expect("the two-entry counted table must allocate");
        let first = Handle::from_parts(Parts::new(0, Generation::MIN));
        let second = Handle::from_parts(Parts::new(1, Generation::MIN));
        slots
            .select(first)
            .ok()
            .and_then(ControlFlow::continue_value)
            .expect("the selected slot must be vacant")
            .insert(Counted(&drops));
        slots
            .select(second)
            .ok()
            .and_then(ControlFlow::continue_value)
            .expect("the selected slot must be vacant")
            .insert(Counted(&drops));
        {
            let removed = slots
                .select(first)
                .ok()
                .and_then(ControlFlow::break_value)
                .expect("the first counted key was inserted")
                .remove();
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
            .select(first)
            .ok()
            .and_then(ControlFlow::continue_value)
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
    let mut slots = (Table::<Handle, _>::try_new(capacity::Count::new(CAPACITY as u32)))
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
                        .select(key)
                        .ok()
                        .and_then(ControlFlow::continue_value)
                        .expect("the selected slot must be vacant")
                        .insert(value);
                    model[index] = Some((key, value));
                    assert_eq!(slots.get(key), Some(&value));
                }
            }
            1 => {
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
                    .select(key)
                    .ok()
                    .and_then(ControlFlow::break_value)
                    .map(|mut entry| {
                        let stored = entry.get_mut();
                        *stored = stored.wrapping_add(turn as u64);
                        if action == 3 { entry.remove() } else { *stored }
                    });
                assert_eq!(actual, expected);
            }
            4 => {
                let expected = model
                    .get(index)
                    .and_then(|entry| entry.as_ref().map(|entry| entry.0));
                assert!(slots.key_at(index) == expected);
            }
            _ if random & 0xfff == 0 => {
                slots.clear();
                model.fill(None);
            }
            _ => assert_eq!(
                slots.get(key).is_some(),
                model.get(index).is_some_and(|entry| {
                    entry.as_ref().is_some_and(|(stored, _)| *stored == key)
                })
            ),
        }

        assert_eq!(
            slots.len(),
            model.iter().filter(|entry| entry.is_some()).count()
        );
    }

    for (index, expected) in model.iter().enumerate() {
        assert!(slots.entry_at(index).map(|(key, value)| (key, *value)) == *expected);
    }
}
