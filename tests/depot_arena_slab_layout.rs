pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{mem, ptr};

use common::{
    alloc::system::Tracker,
    depot::arena::slab::{Aligned, Sent, Slot, Tag},
};
use o3::depot::{
    self,
    arena::slab::{self, entries, key},
    capacity,
    index::Access as _,
    queue::links,
};

#[test]
fn identity_follows_insert() {
    let result = slab::Store::<u8, Tag, 3>::try_new(capacity::Count::new(1));
    let mut table = result.expect("the one-slot exclusive table must allocate");
    {
        let vacant = slab::raw::Vacant::try_new(&mut table);
        assert!(vacant.is_ok());
    }
    let first = (table.insert(1)).expect("vacant exclusive slot");
    assert_eq!(first.generation().get(), 1);
    assert_eq!(table.remove(first), Some(1));

    let vacant = (slab::raw::Vacant::try_new(&mut table)).expect("the removed slot must be reusable");
    let epoch =
        (first.generation().checked_add(1)).expect("the discarded staging generation must exist");
    let stale = key::Handle::from_parts(key::Parts::new(first.index(), epoch));
    {
        assert_eq!(vacant.index().raw(), stale.index());
        let staged = vacant.stage(0);
        assert_eq!(*staged.get(), 0);
    }
    assert_eq!(stale.generation().get(), 2);
    let live = (table.insert(2)).expect("vacant slot after discarded staging");
    assert_eq!(stale.index(), live.index());
    assert_eq!(live.generation().get(), 3);
    assert!(slab::Occupied::try_new(&mut table, stale).is_err());
    assert!(matches!(slab::Occupied::try_new(&mut table, live), Ok(entry) if *entry.get() == 2));
}

#[test]
fn keeps_allocation_layout() {
    assert_eq!(mem::size_of::<slab::Store<u64>>(), 32);
    assert_eq!(mem::size_of::<Option<slab::Store<u64>>>(), 32);
    assert_eq!(mem::size_of::<slab::raw::Vacant<'static, u64>>(), 16);
    assert_eq!(mem::size_of::<Option<slab::raw::Vacant<'static, u64>>>(), 16);
    assert_eq!(
        mem::size_of::<slab::raw::Vacant<'static, u64, (), { u32::MAX }, entries::Interior>>(),
        16
    );
    assert_eq!(
        mem::size_of::<Option<slab::raw::Vacant<'static, u64, (), { u32::MAX }, entries::Interior>>>(),
        16
    );
    assert_eq!(
        mem::size_of::<
            slab::Occupied<'static, u64, (), { u32::MAX }, entries::Exclusive, 1, true, true>,
        >(),
        16
    );
    assert_eq!(mem::size_of::<slab::Entry<'static, u64>>(), 24);
    for count in [0, 1, 3, 8] {
        let bytes = (count as usize * 28 + 7) & !7;
        let calls = usize::from(count != 0);
        let (built, cold) =
            Tracker::measure(|| slab::Store::<u64>::try_new(capacity::Count::new(count)));
        assert_eq!(cold, [calls, bytes, 0, 0]);
        let freed = {
            let mut table = (built).expect("the measured slab extent must allocate");
            let ((), hot) = Tracker::measure(|| {
                for value in 0..count {
                    table
                        .insert(u64::from(value))
                        .as_ref()
                        .expect("required fixture outcome");
                }
                for entry in table.entries() {
                    let mut entry =
                        into_occupied(entry).expect("every measured slot was initialized");
                    *entry.get_mut() += 1;
                }
                assert!(
                    (table
                        .entries()
                        .map(|entry| {
                            let entry = into_occupied(entry).expect("initialized resident");
                            *entry.get()
                        })
                        .sum::<u64>())
                        == (u64::from(count) * u64::from(count + 1) / 2)
                );
            });
            assert_eq!(hot, [0; 4]);
            Tracker::begin()
        };
        let freed = freed.finish();
        assert_eq!((freed.allocations, freed.allocated_bytes), (0, 0));
        assert_eq!(
            (freed.deallocations, freed.deallocated_bytes),
            (calls, bytes)
        );
    }
}

#[test]
fn aligns_both_planes() {
    let (built, cold) =
        Tracker::measure(|| slab::Store::<Aligned>::try_new(capacity::Count::new(3)));
    assert_eq!(cold, [1, 448, 0, 0]);
    let freed = {
        let mut table = (built).expect("the over-aligned slab must allocate");
        for value in 0..3 {
            match table.insert(Aligned(value)) {
                Ok(_) => {}
                outcome => {
                    assert!(outcome.is_ok(), "required fixture outcome");
                    return;
                }
            }
        }
        for (index, entry) in table.entries().enumerate() {
            let mut entry = into_occupied(entry).expect("each aligned slot was initialized");
            let value = entry.get_mut();
            assert_eq!(
                value as *mut Aligned as usize % mem::align_of::<Aligned>(),
                0
            );
            assert_eq!(value.0, index as u8);
            value.0 += 1;
        }
        assert!(
            (table
                .entries()
                .map(|entry| {
                    let entry = into_occupied(entry).expect("aligned resident");
                    u32::from(entry.get().0)
                })
                .sum::<u32>())
                == (6)
        );
        Tracker::begin()
    };
    let freed = freed.finish();
    assert_eq!((freed.allocations, freed.allocated_bytes), (0, 0));
    assert_eq!((freed.deallocations, freed.deallocated_bytes), (1, 448));
}

#[test]
fn keeps_disjoint_slots() {
    let mut table = (slab::Store::<u64>::try_new(capacity::Count::new(4)))
        .expect("allocate four physical slots");
    let old = (table.insert(11)).expect("insert the first physical slot");
    let (next, hot) = Tracker::measure(|| {
        let mut entries = table.entries();
        let mut occupied = entries
            .next()
            .and_then(into_occupied)
            .expect("first resident");
        let mut free = entries.filter_map(|entry| match entry {
            slab::Entry::Vacant(entry) => Some(entry),
            slab::Entry::Occupied(_) => None,
        });
        let a = free.next().expect("first reservation");
        let b = free.next().expect("second reservation");
        let c = free.next().expect("third reservation");
        assert!(free.next().is_none());
        drop(b);
        *occupied.get_mut() = 22;
        let next = c.insert(33);
        drop(a);
        next
    });
    assert_eq!(hot, [0; 4]);
    assert!(matches!(slab::Occupied::try_new(&mut table, old), Ok(entry) if *entry.get() == 22));
    assert!(matches!(slab::Occupied::try_new(&mut table, next), Ok(entry) if *entry.get() == 33));
    table.insert(44).expect("returned reservation");
    table.insert(55).expect("returned reservation");
    assert_eq!(table.insert(66), Err(66));
}

#[test]
fn remove_sees_busy_slot() {
    let slab = slab::Cell::<u32, (), { u32::MAX }, false>::try_new(capacity::Count::new(1))
        .expect("one slot");
    let key = slab.vacancy().expect("empty slab").insert(42);
    let address = {
        let mut entry = slab.entry(key.parts()).expect("inserted slot");
        assert!(slab.entry(key.parts()).is_none());
        *entry.get_mut() = 999;
        ptr::from_mut(entry.get_mut())
    };
    assert_eq!(slab.len(), capacity::Count::new(1));
    let mut entry = slab.entry_at(key.index()).expect("released borrow");
    assert_eq!(ptr::from_mut(entry.get_mut()), address);
    assert_eq!(entry.remove(), 999);
    assert_eq!(slab.len(), capacity::Count::EMPTY);
}

// SAFETY: the fixture retains its just-inserted slot's exclusive owner.

#[test]
fn retains_owner_and_plane() {
    let mut table =
        (slab::Store::<u64>::try_new(capacity::Count::new(1))).expect("one slot must allocate");
    let key = (table.insert(17)).expect("the vacant slot must accept its value");
    let mut context = 29;
    let ((value, observed), delta) = Tracker::measure(|| {
        let live = unsafe { Slot::new(&mut table, key) }.into_live();
        // SAFETY: this shared view retains the original slab and the same initialized slot and plane.
        let read = unsafe {
            let (slot, key) = live.as_ref().into_inner();
            depot::raw::Proof::new((
                slot.owner(),
                <links::Index as depot::raw::Word>::from_offset(key.index() as usize),
            ))
        };
        let read = slab::Store::<_>::value::<Sent>(read);
        assert_eq!(*read, 17);
        // SAFETY: this splits the retained root without changing its slot or plane.
        let live = unsafe {
            let (slot, key) = live.into_inner();
            depot::raw::Proof::new((
                slot.into_owner(),
                <links::Index as depot::raw::Word>::from_offset(key.index() as usize),
            ))
        };
        let mut slot: slab::Occupied<'_, u64> = slab::Occupied::from_live::<Sent>(live);
        assert_eq!(*slot.get(), 17);
        *slot.get_mut() = 43;
        context += 1;
        let observed = slot.key();
        let (vacant, value) = slot.take();
        let slot: slab::Occupied<'_, u64> = vacant.occupy(value);
        (slot.remove(), observed)
    });
    assert_eq!((value, context), (43, 30));
    assert!((observed) == (key));
    assert_eq!(delta, [0, 0, 0, 0]);
    assert_eq!(table.len(), o3::depot::capacity::Count::EMPTY);
    assert!(slab::Occupied::try_new(&mut table, key).is_err());
    let reused = (table.insert(71)).expect("removal must release the slot");
    assert_eq!(reused.index(), key.index());
    assert!((reused.generation()) != (key.generation()));
    assert!(matches!(slab::Occupied::try_new(&mut table, reused), Ok(entry) if *entry.get() == 71));
}

fn into_occupied<T>(
    entry: slab::Entry<'_, T>,
) -> Option<slab::Occupied<'_, T, (), { u32::MAX }, entries::Exclusive, 1, false>> {
    match entry {
        slab::Entry::Occupied(entry) => Some(entry),
        _ => None,
    }
}
