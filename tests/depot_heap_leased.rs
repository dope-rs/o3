pub mod common;

use std::{array, cell::Cell, ptr, slice};

use common::{
    alloc::{owner::Aligned, system::Tracker, tail::Entry},
    depot::model::drops::Tracked,
};
use o3::{
    alloc,
    base::cell::region,
    depot::heap::leased::{State, Storage},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn admits_timer_extent() -> Result<(), alloc::Error> {
    let idle = Tracker::begin();
    for (capacity, error) in [
        (u32::MAX as usize - 1, alloc::Error::Overflow),
        (u32::MAX as usize, alloc::Error::Overflow),
        (1, alloc::Error::Exhausted),
    ] {
        let result = Tracker::fail_after(0, || Storage::<Aligned, Entry>::try_new(capacity));
        assert_eq!(result.err(), Some(error));
    }
    const WIDTH: usize = 1 << (usize::BITS / 2);
    let huge = Tracker::fail_after(0, || Storage::<(), [u8; WIDTH]>::try_new(WIDTH / 2));
    assert_eq!(huge.err(), Some(alloc::Error::Overflow));
    Tracker::fail_after(0, || Storage::<(), ()>::try_new(0))?;
    idle.finish().assert_idle();
    for (capacity, bytes, arm) in [
        (0, 0, false),
        (1, 512, false),
        (1, 512, true),
        (3, 1024, true),
    ] {
        let count = usize::from(capacity != 0);
        let drops = Cell::new(Some(0));
        let (store, cold) = Tracker::measure(|| {
            Tracker::fail_after(count, || Storage::<Aligned, Entry>::try_new(capacity))
        });
        assert_eq!(cold, [count, bytes, 0, 0]);
        let store = store?;
        let lifetime = Tracker::begin();
        region::Seed::scope(&mut (), |seed, ()| {
            let mut heap = store.bind::<(), _, _>(seed);
            let hot = Tracker::begin();
            assert!(heap.minimum().is_none());
            for i in 0..capacity {
                let entry = Entry::new(i);
                entry.drops.set(Some(&drops));
                let lease = heap.vacancy().expect("free").lease(entry);
                let slot = heap.select(&lease);
                if arm {
                    let key = Aligned(i as u8);
                    assert!(ptr::from_ref(slot.set::<true>(key)).is_aligned());
                    assert_eq!(heap.select(&lease).state(), State::Armed(&key));
                } else {
                    assert_eq!(slot.state(), State::Idle);
                    assert_eq!(slot.resident().index, i);
                }
            }
            assert!(heap.vacancy().is_none());
            assert_eq!(drops.get(), Some(0));
            hot.finish().assert_idle();
        });
        lifetime.assert_freed(count, bytes);
        assert_eq!(drops.get(), Some(capacity));
    }
    Ok(())
}

#[test]
fn leases_timer_slots() -> Result<(), alloc::Error> {
    for (prior, next) in [(4, 1), (4, 2), (0, 3)] {
        let storage = Storage::try_new(3)?;
        region::Seed::scope(&mut (), |seed, ()| {
            let mut heap = storage.bind::<(), _, _>(seed);
            let leases = [0, 1, 2].map(|i| heap.vacancy().expect("free slot").lease(i));
            heap.select(&leases[2]).set::<false>(2);
            heap.select(&leases[1]).set::<false>(2);
            heap.select(&leases[0]).set::<false>(prior);
            assert_eq!(heap.select(&leases[0]).set::<true>(next), &0);
            let mut expected = [(next, 0), (2, 1), (2, 2)];
            expected.sort_unstable();
            for (rank, slot) in expected {
                let lease = &leases[slot];
                assert_eq!(heap.select(lease).state(), State::Armed(&rank));
                assert_eq!(heap.minimum().expect("preview").priority(), &rank);
                assert_eq!(heap.peek(), Some(&rank));
                assert_eq!(heap.minimum().expect("still due").fire(), &slot);
                let selected = heap.select(lease);
                assert_eq!(selected.state(), State::Fired);
                if slot != 2 {
                    assert_eq!(selected.clear(), (None, &slot));
                    assert_eq!(heap.select(lease).state(), State::Idle);
                }
            }
            assert!(heap.peek().is_none());
            let [first, _, fired] = leases;
            assert_eq!(heap.remove(first), (0, None));
            let reused = heap.vacancy().expect("released").lease(41);
            assert_eq!(*heap.select(&reused).resident(), 41);
            assert_eq!(heap.remove(fired), (2, None));
        });
    }
    Ok(())
}

#[test]
fn drops_leased_rows() -> Result<(), alloc::Error> {
    let items = [const { Cell::new(Some(0)) }; 3];
    let [left, right, new] = [0, 1, 2].map(|index| {
        let entry = Entry::new(index);
        entry.drops.set(Some(&items[index]));
        entry
    });
    let ranks = [const { Cell::new(Some(0)) }; 8];
    let [
        old,
        rejected,
        due,
        cleared,
        released,
        retained,
        held,
        rearmed,
    ] = ranks
        .each_ref()
        .map(|count| Tracked::try_new(0, slice::from_ref(count)).expect("counter"));
    let start = Tracker::begin();
    let storage = Storage::try_new(2)?;
    assert_eq!(start.finish().allocations, 1);
    let (removed, priority) = region::Seed::scope(&mut (), |seed, ()| {
        let mut heap = storage.bind::<(), _, _>(seed);
        let hot = Tracker::begin();
        let a = heap.vacancy().expect("first").lease(left);
        let b = heap.vacancy().expect("second").lease(right);
        heap.select(&b).set::<false>(held);
        let address = ptr::from_ref(heap.select(&a).set::<false>(old));
        assert!(address.is_aligned());
        heap.select(&a).set::<false>(rejected);
        assert_eq!([ranks[0].get(), ranks[1].get()], [Some(0), Some(1)]);
        heap.select(&a).set::<true>(due);
        assert_eq!(ranks[0].get(), Some(1));
        let fired = heap.minimum().expect("armed").fire();
        assert_eq!(ptr::from_ref(fired), address);
        assert_eq!(ranks[2].get(), Some(1));
        drop(heap.select(&b).clear().0.expect("surviving rank"));
        assert_eq!(ranks[6].get(), Some(1));
        heap.select(&b).set::<true>(rearmed);
        heap.select(&a).set::<false>(cleared);
        let (cleared, same) = heap.select(&a).clear();
        assert_eq!(ptr::from_ref(same), address);
        assert_eq!(ranks[3].get(), Some(0));
        drop(cleared.expect("rearmed"));
        heap.select(&a).set::<true>(released);
        let removed = heap.remove(a);
        assert_eq!(heap.minimum().expect("survivor").fire().index, 1);
        assert_eq!(ranks[7].get(), Some(1));
        let reused = heap.vacancy().expect("released slot").lease(new);
        assert_eq!(heap.select(&reused).resident().index, 2);
        heap.select(&reused).set::<true>(retained);
        let (expired, priority) = heap.remove(b);
        assert_eq!(expired.index, 1);
        assert!(priority.is_none());
        drop(expired);
        hot.finish().assert_idle();
        removed
    });
    assert_eq!(removed.index, 0);
    assert_eq!(items.each_ref().map(Cell::get), [Some(0), Some(1), Some(1)]);
    assert_eq!(ranks[4].get(), Some(0));
    drop((removed, priority.expect("armed removal")));
    assert_eq!(items.map(Cell::into_inner), [Some(1); 3]);
    assert_eq!(ranks.map(Cell::into_inner), [Some(1); 8]);
    Ok(())
}

#[test]
fn matches_schedule_model() -> Result<(), alloc::Error> {
    let store = Storage::try_new(32)?;
    region::Seed::scope(&mut (), |seed, ()| {
        let mut heap = store.bind::<(), _, _>(seed);
        let slots = array::from_fn::<_, 32, _>(|i| heap.vacancy().expect("free").lease(i as u64));
        let ranks = array::from_fn::<_, 128, _>(|i| i as u64);
        let mut model = [State::Idle; 32];
        let mut first = None;
        let mut random = 0x9e37_79b9_7f4a_7c15_u64;
        for step in 0..16_384 {
            random ^= random << 7;
            random ^= random >> 9;
            let i = random as usize & 31;
            let op = random >> 61;
            if op < 6 {
                let slot = heap.select(&slots[i]);
                assert_eq!(slot.state(), model[i]);
                model[i] = if op < 4 {
                    let rank = &ranks[random.rotate_left(23) as usize & 127];
                    slot.set::<true>(*rank);
                    State::Armed(rank)
                } else {
                    slot.clear();
                    State::Idle
                };
            } else if let Some((rank, index)) = first {
                let due = heap.minimum().expect("armed");
                assert_eq!(due.priority(), rank);
                assert_eq!(*due.fire(), index as u64);
                model[index] = State::Fired;
            }
            first = model
                .iter()
                .enumerate()
                .filter_map(|(index, &state)| match state {
                    State::Armed(rank) => Some((rank, index)),
                    State::Fired | State::Idle => None,
                })
                .min();
            assert_eq!(heap.peek(), first.map(|(rank, _)| rank));
            if step & 255 == 0 {
                for (index, key) in slots.iter().enumerate() {
                    let slot = heap.select(key);
                    assert_eq!(slot.state(), model[index]);
                    assert_eq!(*slot.resident(), index as u64);
                }
            }
        }
        for (index, key) in slots.into_iter().enumerate() {
            assert_eq!(heap.remove(key).0, index as u64);
        }
    });
    Ok(())
}
