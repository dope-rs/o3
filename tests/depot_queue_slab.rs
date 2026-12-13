pub mod common;

use std::{cell::Cell, mem};

use common::{
    Counted,
    depot::queue::indexed::slab::{Tag, layout::Aligned},
};
use o3::depot::{capacity, queue::indexed::slab};

#[test]
fn rejects_stale_handles() {
    let mut fifo = slab::Slab::<usize, Tag>::try_from(capacity::Count::new(2)).expect("two slots");
    let [stale, second] = [10, 20].map(|value| fifo.vacant().expect("slot").insert(value).key());

    fifo.entry(stale).expect("live fifo entry").push_back();
    assert_eq!(fifo.front_pair(), Some((second, &20)));
    fifo.entry(stale).expect("live fifo entry").push_back();
    assert_eq!(fifo.entry(stale).expect("live fifo entry").remove(), 10);
    let fresh = fifo.vacant().expect("reused slot").insert(30).key();
    assert_eq!(fresh.index(), stale.index());
    assert_ne!(fresh, stale);
    assert!(fifo.entry(stale).is_none());
    assert_eq!(fifo.front_pair(), Some((second, &20)));
}

#[test]
fn retires_failed_epoch() {
    let mut fifo = slab::Slab::<usize, Tag, 1>::try_from(capacity::Count::new(1)).expect("slot");
    let (stale, issued) = fifo.vacant().expect("first epoch").key();
    drop(issued);
    assert!(fifo.entry(stale).is_none());
    assert!(fifo.is_empty());
    assert_eq!(fifo.available(), 0);
    assert!(fifo.vacant().is_none());
}

#[test]
fn aligns_and_drops() {
    let drops = [Cell::new(Some(0)), Cell::new(Some(0))];
    {
        let mut fifo = slab::Slab::<Aligned<'_>, Tag>::try_from(capacity::Count::new(2))
            .expect("two aligned slots");
        for drops in &drops {
            let _ = fifo
                .vacant()
                .expect("vacant aligned slot")
                .insert(Aligned(Counted(drops)));
        }

        let addr = fifo.front_pair().expect("aligned fifo front").1 as *const Aligned<'_> as usize;
        assert_eq!(addr % mem::align_of::<Aligned<'_>>(), 0);
        drop(fifo.pop_front().expect("first aligned owner"));
        assert_eq!(drops.each_ref().map(Cell::get), [Some(1), Some(0)]);
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}
