use std::ptr;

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
