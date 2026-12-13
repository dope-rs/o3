use std::{ptr, rc::Rc};

use crate::common::alloc::system::Tracker;
use o3::alloc;
use o3::base::num::raw::Word;
use o3::depot::{
    arena::slab::key::{Generation, Handle, Parts},
    capacity::{Count, Limit},
    heap::{self, keyed, raw},
    map::Entry,
    queue::links::Index,
    raw::Proof,
};

#[test]
fn preserves_split_storage() -> Result<(), heap::Error> {
    let mut heap = raw::Capacity::<(Index, u32), u32, u32>::try_new(Count::new(7))?.repeat(73)?;
    assert_eq!(heap.values(), &[73; 7]);
    let resident = ptr::from_ref(&heap.values()[6]);
    for (slot, value) in [10, 30, 20, 40, 50, 25, 21].into_iter().enumerate() {
        // SAFETY: each distinct slot is below this admitted seven-slot extent.
        let index = unsafe { Index::from_offset(slot) };
        unsafe { raw::View::new(&mut heap).append((index, value)) };
    }
    // SAFETY: slot six remains live in this same root through every replacement.
    let index = unsafe { Index::from_offset(6) };
    *unsafe { heap.resident_mut(index) } = 99;
    for value in [22, 22, 5, 21] {
        let position = unsafe { heap.position(index) };
        unsafe { raw::View::new(&mut heap).replace(position, (index, value)) };
    }
    let position = heap.tail()[3];
    assert_eq!(unsafe { raw::View::new(&mut heap).remove(position) }.1, 40);
    assert_eq!(heap.tail()[6], 1);
    for value in [10, 20, 21, 25, 30, 50] {
        assert_eq!(unsafe { raw::View::new(&mut heap).remove(0) }.1, value);
    }
    assert!(heap.tail().iter().all(|position| *position == u32::MAX));
    let lane = &heap.values()[6];
    assert_eq!((ptr::from_ref(lane), *lane), (resident, 99));
    Ok(())
}

#[test]
fn decreases_priority() -> Result<(), heap::Error> {
    let mut heap =
        raw::Capacity::<(Index, Rc<u32>), u32, ()>::try_new(Count::new(2))?.allocate()?;
    let [first, second] = [0, 1].map(|i| Index::try_new(i).expect("index"));
    let original = Rc::new(7);
    // SAFETY: the two distinct indices fill this admitted extent in increasing priority order.
    unsafe {
        raw::View::new(&mut heap).append((first, Rc::new(5)));
        raw::View::new(&mut heap).append((second, Rc::clone(&original)));
    }
    for proposed in [7, 8].map(Rc::new) {
        // SAFETY: the second key remains in place after a refused decrease.
        unsafe { raw::View::decrease(&mut heap, 1, (second, proposed.clone())) };
        assert_eq!(Rc::strong_count(&proposed), 1);
        assert_eq!(Rc::strong_count(&original), 2);
        assert_eq!(heap.tail(), &[0, 1]);
    }
    // SAFETY: the same key is still at one and rises to the root.
    unsafe { raw::View::decrease(&mut heap, 1, (second, Rc::new(3))) };
    assert_eq!(Rc::strong_count(&original), 1);
    assert_eq!(heap.tail(), &[1, 0]);
    // SAFETY: the second key owns the root, and both removals have a live minimum.
    unsafe {
        raw::View::decrease(&mut heap, 0, (second, Rc::new(2)));
        for expected in [(second, 2), (first, 5)] {
            let (key, rank) = raw::View::new(&mut heap).remove(0);
            assert_eq!((key, *rank), expected);
        }
    }
    Ok(())
}

#[test]
fn restarts_full() -> Result<(), heap::Error<Limit<3>>> {
    let capacity = Limit::<3>::fixed::<3>();
    let mut heap = keyed::Queues::<_, Rc<Index>, 3>::try_new(capacity, 7)?;
    let [low, mid, high, outside] = [0, 1, 2, 3].map(|i| Index::try_new(i).expect("index"));
    let resident = Rc::clone(heap.get_mut(1).expect("resident"));
    assert!(heap.occupied(outside).is_none() && heap.vacant(outside).is_none());
    assert_eq!(heap.first(), Some((low, 7)));
    heap.occupied(mid).expect("occupied").remove();
    assert_eq!(heap.clear(), 2);
    for count in 0..=3 {
        for key in [high, low, mid].into_iter().take(count) {
            let mut row = heap.vacant(key).expect("vacant");
            assert_eq!(**row.resident(), key);
            row.insert(2);
        }
        assert_eq!(heap.first(), (count != 0).then_some((high, 2)));
        assert_eq!(heap.clear(), count as u32);
    }
    assert!(Rc::ptr_eq(&resident, heap.get(1).expect("retained")));
    let result = Tracker::fail_after(0, || {
        let reverse = alloc::Global.try_repeat(capacity.get(), None::<Index>)?;
        Ok((heap, reverse))
    });
    assert!(matches!(result, Err(alloc::Error::Exhausted)));
    assert_eq!(Rc::strong_count(&resident), 1);
    Ok(())
}

#[test]
fn reuses_sparse_lane() -> Result<(), heap::Error> {
    let mut heap = keyed::Table::try_lanes(Count::new(2))?;
    let [low, high] = [0, 1].map(|i| Index::try_new(i).expect("index"));
    for (key, value) in [(high, 9), (low, 3)] {
        let Ok(Entry::Vacant(row)) = heap.try_entry(key) else {
            unreachable!("vacant")
        };
        *row.insert_with(1, value) += 1;
    }
    let first = heap.first_mut().expect("physical tie").row;
    assert_eq!(first.key(), low);
    assert_eq!(*first.reset(2), 4);
    let mut second = heap.first_mut().expect("earlier").row;
    assert_eq!(*second.lane(), 10);
    second.commit(None);
    let Ok(Entry::Vacant(row)) = heap.try_entry(high) else {
        unreachable!("vacant")
    };
    row.insert_with(0, 5);
    assert_eq!(*heap.first_mut().expect("reused").row.lane(), 5);
    Ok(())
}

#[test]
fn moves_priority() -> Result<(), heap::Error> {
    let mut heap = keyed::Table::<Index, _>::try_new(Count::new(3))?;
    let [later, due, old, gone] = [7, 2, 9, 8].map(Rc::new);
    for (key, priority) in Index::positions(0..3).zip([&later, &old, &gone]) {
        keyed::Table::vacant(unsafe { Proof::vacant(&mut heap, key) }).insert(Rc::clone(priority));
    }
    for (key, next) in Index::positions(1..3).zip([Some(Rc::clone(&due)), None]) {
        let Entry::Occupied(row) = keyed::Table::entry(unsafe { Proof::physical(&mut heap, key) })
        else {
            unreachable!("occupied")
        };
        row.commit(next);
    }
    assert_eq!(Rc::strong_count(&old), 1);
    assert_eq!(Rc::strong_count(&gone), 1);
    let Ok(Entry::Occupied(row)) = heap.try_entry(Index::try_new(1).expect("key")) else {
        unreachable!("occupied")
    };
    row.decrease(Rc::new(*due));
    assert!(Rc::ptr_eq(&heap.first_ref().expect("due").1, &due));
    let (_, taken) = heap.minimum().expect("due").remove();
    drop(heap);
    assert!(Rc::ptr_eq(&taken, &due));
    assert_eq!(Rc::strong_count(&later), 1);
    drop(taken);
    assert_eq!(Rc::strong_count(&due), 1);
    Ok(())
}

#[test]
fn follows_resident() -> Result<(), heap::Error> {
    let mut heap = keyed::Table::repeat(Count::new(2), 0)?;
    let [first, second] = [0, 1].map(|i| Index::try_new(i).expect("index"));
    let mut row = keyed::Table::vacant(unsafe { Proof::vacant(&mut heap, second) });
    *row.resident() = 7;
    row.insert(5);
    keyed::Table::vacant(unsafe { Proof::vacant(&mut heap, first) }).insert(2);
    let Entry::Occupied(row) = keyed::Table::entry(unsafe { Proof::physical(&mut heap, second) })
    else {
        unreachable!("occupied")
    };
    assert_eq!(row.remove(), 1);
    let Entry::Vacant(row) = keyed::Table::entry(unsafe { Proof::physical(&mut heap, second) })
    else {
        unreachable!("vacant")
    };
    assert_eq!(*row.into_inner(), 7);
    Ok(())
}

#[test]
fn retires_before_reuse() -> Result<(), heap::Error> {
    let epoch = Generation::MIN;
    let old = Handle::<()>::from_parts(Parts::new(0, epoch));
    let other = Handle::from_parts(Parts::new(1, epoch));
    let next = Handle::from_parts(Parts::new(0, epoch.checked_add(1).expect("generation")));
    let mut heap = keyed::Table::repeat(Count::new(2), 0)?;
    for (key, rank) in [(old, 1), (other, 2), (next, 3)] {
        if key == next {
            heap.first_mut().expect("old minimum").row.remove();
        }
        let Ok(Entry::Vacant(row)) = heap.try_entry(key) else {
            unreachable!("vacant")
        };
        *row.insert(rank).into_inner() = rank;
    }
    assert!(matches!(
        heap.try_entry(old),
        Err(keyed::Error::Conflict { .. })
    ));
    assert_eq!(heap.first_mut().expect("other").row.remove(), 0);
    let mut head = heap.first_mut().expect("new member");
    assert_eq!(
        (head.row.key(), head.priority, *head.row.resident()),
        (next, 3, 3)
    );
    Ok(())
}
