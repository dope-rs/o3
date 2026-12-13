pub mod common;

use std::{cell::Cell, ptr};

use common::Order;
use o3::{base::cell::region, mem};

#[test]
fn retains_then_hands_off() {
    let drops = Cell::new(Some(0));
    region::Seed::scope(&mut (), |seed, ()| {
        let live = mem::raw::Cohort::new(seed);
        let mut entries = [1, 2].map(|value| live.member(Order(&drops, value)));
        let first = ptr::from_ref(live.members().get(&entries[0]));
        let mut visits = 0;
        let Ok(live) = live.retain(entries.iter_mut().zip([1, 2]), |order, index| {
            assert_eq!(order.1, index);
            visits += 1;
            Ok::<_, ()>(())
        }) else {
            unreachable!("retain")
        };
        assert_eq!(visits, 2);
        assert_eq!(first, ptr::from_ref(live.members().get(&entries[0])));
        let mut ready = live.entries(entries.iter_mut().zip([1, 2]));
        let (slot, index) = ready.next().expect("first endpoint");
        assert_eq!((first, 1), (ptr::from_ref(slot.get()), index));
        slot.clear();
        assert_eq!(drops.get(), Some(1));
    });
    assert_eq!(drops.get(), Some(12));
}

#[test]
fn rejects_and_keeps_rest() {
    let drops = Cell::new(Some(0));
    region::Seed::scope(&mut (), |seed, ()| {
        let live = mem::raw::Cohort::new(seed);
        let mut entries = [1, 2, 3, 4].map(|value| live.member(Order(&drops, value)));
        let mut handoff = [0; 3];
        let started = entries.iter_mut().zip(&mut handoff);
        let Err((mixed, first)) = live.retain(started, |value, status| {
            if value.1 == 2 {
                assert_eq!(drops.get(), Some(1));
                return Ok(());
            }
            *status = value.1;
            Err(value.1)
        }) else {
            unreachable!("partial")
        };
        assert_eq!((first, handoff, drops.get()), (1, [1, 0, 3], Some(13)));
        for (entry, status) in mixed.entries(entries.iter_mut().zip(&mut handoff)) {
            *status = entry.get().1;
            entry.clear();
        }
        assert_eq!((handoff, drops.get()), ([1, 2, 3], Some(132)));
    });
    assert_eq!(drops.get(), Some(1324));
}
