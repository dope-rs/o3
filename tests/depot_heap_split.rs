pub mod common;

use std::ptr;

use common::depot::model::Lcg;
use o3::depot::{
    capacity::Count,
    heap::{self, raw},
    queue::links::Index,
    raw::Word,
};

#[test]
fn preserves_split_storage() -> Result<(), heap::Error> {
    let mut heap = raw::Capacity::<(Index, u32), u32, u32>::try_new(Count::new(7))?.repeat(73)?;
    assert_eq!(heap.values(), &[73; 7]);
    let resident = ptr::from_ref(&heap.values()[6]);
    for (slot, value) in [10, 30, 20, 40, 50, 25, 21].into_iter().enumerate() {
        // SAFETY: each distinct slot is below this admitted seven-slot extent.
        let index = unsafe { Index::from_offset(slot) };
        unsafe { raw::Source::append(&mut heap, (index, value)) };
    }
    // SAFETY: slot six remains live in this same root through every replacement.
    let index = unsafe { Index::from_offset(6) };
    *unsafe { heap.resident_mut(index) } = 99;
    for value in [22, 22, 5, 21] {
        let position = unsafe { heap.position(index) } as usize;
        unsafe { raw::Source::replace::<true>(&mut heap, position, (index, value)) };
    }
    let position = heap.tail()[3] as usize;
    assert_eq!(unsafe { raw::Source::remove(&mut heap, position) }.1, 40);
    assert_eq!(heap.tail()[6], 1);
    for value in [10, 20, 21, 25, 30, 50] {
        assert_eq!(unsafe { raw::Source::remove(&mut heap, 0) }.1, value);
    }
    assert!(heap.tail().iter().all(|position| *position == u32::MAX));
    let lane = unsafe { heap.resident(index) };
    assert_eq!((ptr::from_ref(lane), *lane), (resident, 99));
    Ok(())
}

#[test]
fn matches_heap_model() -> Result<(), heap::Error> {
    let mut heap =
        raw::Capacity::<(Index, u32), u32, (), Count, true>::try_new(Count::new(64))?.allocate()?;
    for (slot, priority) in [(7, 9), (5, 3), (2, 3), (0, 3), (6, 1)] {
        // SAFETY: these distinct slots fit this root and each is absent.
        let index = unsafe { Index::from_offset(slot) };
        unsafe { raw::Source::append(&mut heap, (index, priority)) };
    }
    for expected in [(6, 1), (0, 3), (2, 3), (5, 3), (7, 9)] {
        let (index, priority) = unsafe { raw::Source::remove(&mut heap, 0) };
        assert_eq!((index.get(), priority), expected);
    }

    let mut model = [None; 64];
    let mut rng = Lcg::<1>::new(1u64);
    let steps = if cfg!(miri) { 500 } else { 10_000 };
    for _ in 0..steps {
        let state = rng.advance();
        let slot = (state as usize >> 16) & 63;
        let priority = (state >> 32) as u32;
        match state & 3 {
            0 | 1 => {
                if model[slot].is_none() {
                    // SAFETY: the model and reverse plane retain this absent bounded slot.
                    let index = unsafe { Index::from_offset(slot) };
                    unsafe { raw::Source::append(&mut heap, (index, priority)) };
                    model[slot] = Some(priority);
                }
            }
            2 => {
                if let Some(priority) = model[slot].take() {
                    let position = heap.tail()[slot] as usize;
                    let (index, actual) = unsafe { raw::Source::remove(&mut heap, position) };
                    assert_eq!((index.get(), actual), (slot, priority));
                }
            }
            _ => {
                let expected = model
                    .iter()
                    .enumerate()
                    .filter_map(|(index, priority)| priority.map(|priority| (priority, index)))
                    .min();
                // SAFETY: the model retains this same initialized heap prefix.
                let actual =
                    unsafe { heap.heap_first() }.map(|(index, priority)| (*priority, index.get()));
                assert_eq!(actual, expected);
            }
        }
        assert_eq!(heap.state as usize, model.iter().flatten().count());
        for (slot, expected) in model.iter().enumerate() {
            let position = heap.tail()[slot];
            if let Some(expected) = expected {
                assert!(position < heap.state);
                // SAFETY: this live reverse position is inside the initialized prefix.
                let (index, actual) = unsafe { heap.as_ref()[position as usize].assume_init_ref() };
                assert_eq!((index.get(), actual), (slot, expected));
            } else {
                assert_eq!(position, u32::MAX);
            }
        }
    }
    Ok(())
}
