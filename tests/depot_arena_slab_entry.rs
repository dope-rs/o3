pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{
    cell::{self, Cell},
    mem, ptr,
};

use common::{Counted, alloc::system::Tracker};
use o3::depot::{
    arena::slab::{
        self, external,
        key::{self, Generation, Observation},
        lookup,
        raw::Occupied,
    },
    capacity::{self, Count},
};

#[test]
fn observes_physical_slots() {
    let mut table =
        (slab::Store::<u64, (), 2>::try_new(capacity::Count::new(1))).expect("slab allocation");
    assert_eq!(
        Occupied::try_at(&mut table, 1).err(),
        Some(lookup::Error::Index {
            index: 1,
            capacity: Count::new(1)
        })
    );
    assert_eq!(
        Occupied::try_at(&mut table, 0).err(),
        Some(lookup::Error::Free { index: 0 })
    );
    let first = (table.insert(7)).expect("first insertion");
    assert_eq!(table.remove(first), Some(7));
    assert!(
        matches!(Occupied::try_new(&mut table, first).map_err(o3::mem::Rejected::into_parts),
                     Err((key, Observation::Free { actual })) if key == first && actual.get() == 2)
    );
    let second = (table.insert(11)).expect("second insertion");
    let current = Occupied::try_at(&mut table, 0).expect("occupied slot");
    assert_eq!((current.key(), current.remove()), (second, 11));
    assert_eq!(
        Occupied::try_at(&mut table, 0).err(),
        Some(lookup::Error::Retired {
            index: 0,
            retired: ()
        })
    );
}

#[test]
fn retains_reservations() {
    let mut table = (slab::Store::<u8>::try_new(capacity::Count::new(1))).expect("slab allocation");
    let reserved = (slab::raw::Vacant::try_new(&mut table)).expect("vacancy");
    let key = key::Handle::from_parts(key::Parts::new(0, Generation::MIN));
    mem::forget(reserved);
    assert!(
        Occupied::try_new(&mut table, key).is_err_and(|error| error.into_parts()
            == (
                key,
                Observation::Reserved {
                    actual: key.generation()
                }
            ))
    );
    assert!(
        (Occupied::try_at(&mut table, key.index()).map(|entry| (*entry.get(), entry.key())))
            == (Err(lookup::Error::Reserved { index: key.index() }))
    );
    assert_eq!(table.len(), o3::depot::capacity::Count::EMPTY);
}

#[test]
fn drops_forgotten() {
    let count = Cell::new(Some(0));
    {
        let table = (slab::Cell::<Counted<&Cell<Option<usize>>>, (), { u32::MAX }, false>::try_new(
            capacity::Count::new(3),
        ))
        .expect("slab allocation");
        let vacancy = (table.vacancy()).expect("vacancy");
        mem::forget(vacancy.stage(Counted(&count)));
        let vacancy = (table.vacancy()).expect("second insertion");
        let key = vacancy.insert(Counted(&count));
        let entry = (table.entry(key.parts())).expect("the published generation is removable");
        entry.discard();
        assert_eq!(count.get(), Some(1));
    }
    assert_eq!(count.get(), Some(2));
}

#[test]
fn stages_external_slot() {
    let mut slab = external::Exclusive::<usize, Generation<{ u8::MAX as u32 }>>::try_new(
        capacity::Count::new(1),
    )
    .expect("the one-slot external slab must allocate");
    let key = {
        let grant = (slab.try_grant()).expect("the first external identity must be available");
        let vacant = grant.reserve();
        let key = vacant.key();
        let mut staged = vacant.stage(11);
        assert_eq!(staged.get(), &11);
        *staged.get_mut() = 13;
        let size = mem::size_of_val(&staged);
        let occupied = staged.commit();
        assert_eq!(mem::size_of_val(&occupied), size);
        assert_eq!(occupied.get(), &13);
        key
    };
    assert_eq!(slab.get(key), Some(&13));
    assert_eq!(slab.occupied(key).map(|entry| entry.remove()), Some(13));

    let grant = (slab.try_grant()).expect("the removed external slot must be available");
    assert_eq!(grant.reserve().stage(17).reject(), 17);
    assert_eq!(slab.len(), o3::depot::capacity::Count::EMPTY);
}

#[test]
fn drops_abandoned_stage() {
    let drops = Cell::new(Some(0));
    let mut slab = external::Exclusive::<(_, usize), Generation<{ u8::MAX as u32 }>>::try_new(
        capacity::Count::new(1),
    )
    .expect("the one-slot external slab must allocate");
    {
        let grant = (slab.try_grant()).expect("the first external identity must be available");
        let staged = grant.reserve().stage((Counted(&drops), 19));
        assert_eq!(staged.get().1, 19);
    }
    assert_eq!(drops.get(), Some(1));
    assert_eq!(slab.len(), o3::depot::capacity::Count::EMPTY);
}

#[test]
fn retains_occupancy() {
    use external::{errors, shared};
    use o3::depot::arena::slab::lookup;

    let storage =
        shared::Storage::<usize, Generation<{ u8::MAX as u32 }>>::try_new(capacity::Count::new(1))
            .expect("shared storage allocation");
    let vacant = (storage.vacancy()).expect("initial vacancy");
    let key = vacant.insert(11);
    let held = storage.try_entry(key);
    let mut held = held.expect("external key must retain its original logical generation");
    assert!(matches!(
        storage.try_entry(key),
        Err(errors::Lookup::Physical {
            key: seen,
            cause: lookup::Error::Busy { index: 0, borrow: () },
        }) if seen == key
    ));
    *held.get_mut() += 2;
    assert_eq!(*held.get_mut(), 13);
    *held.get_mut() += 5;
    assert_eq!(*held.get_mut(), 18);
    let value = held.remove();
    assert_eq!(value, 18);
    let vacant = storage
        .vacancy()
        .expect("released capacity retains its logical cursor");
    let next = vacant.insert(23);
    assert_eq!(next.index(), key.index());
    assert!(matches!(
        storage.try_entry(key),
        Err(errors::Lookup::Generation { key: seen, actual })
            if seen == key && actual == next.generation()
    ));
    let held = storage.try_entry(next);
    let held = held.expect("external key must retain its original logical generation");
    assert_eq!(held.remove(), 23);
    assert!(storage.is_empty());
}

#[test]
fn restores_exact_identity() {
    let mut table =
        (slab::Store::<u64>::try_new(capacity::Count::new(3))).expect("slab must allocate");
    let (first, middle, last) = (
        (table.insert(11)).expect("three slots must insert"),
        (table.insert(23)).expect("three slots must insert"),
        (table.insert(37)).expect("three slots must insert"),
    );
    {
        let entry = Occupied::try_new(&mut table, middle)
            .expect("slab key must retain its original slot observation");

        let ((entry, prior), delta) = Tracker::measure(|| {
            let (slot, prior) = entry.take();
            (slot.occupy(prior + 1), prior)
        });
        assert_eq!(delta, [0; 4]);
        assert_eq!(prior, 23);
        assert!((entry.key()) == (middle));
        assert_eq!(*entry.get(), 24);
    }
    assert!((table.len()) == (capacity::Count::new(3)));
    assert!((table.remove(first)) == (Some(11)));
    assert!((table.remove(last)) == (Some(37)));
    assert!((table.remove(middle)) == (Some(24)));
    assert_eq!(table.len(), o3::depot::capacity::Count::EMPTY);
}

#[test]
fn drop_retires_identity() {
    let drops = cell::Cell::new(Some(0));
    let mut table = (slab::Store::<Counted<&cell::Cell<Option<usize>>>, (), 2>::try_new(
        capacity::Count::new(1),
    ))
    .expect("slab must allocate");
    let first = (table.insert(Counted(&drops))).expect("slab must retain capacity for this item");
    let last = {
        let value = {
            let mut entry = Occupied::try_new(&mut table, first)
                .expect("slab key must retain its original slot observation");
            // SAFETY: move the value once before retiring its exact exclusive slot.
            unsafe {
                let value = ptr::read(entry.get_mut());
                entry.release();
                value
            }
        };
        assert_eq!(value.0.get(), Some(0));
        assert!(Occupied::try_new(&mut table, first).is_err());
        (table.insert(Counted(&drops))).expect("slab must retain capacity for this item")
    };
    assert_eq!(drops.get(), Some(1));
    assert_eq!(first.index(), last.index());
    assert!((first.generation()) != (last.generation()));
    {
        let entry = Occupied::try_new(&mut table, last)
            .expect("slab key must retain its original slot observation");
        let taken = entry.take();
        assert_eq!(taken.1.0.get(), Some(1));
    }
    assert_eq!(drops.get(), Some(2));
    assert_eq!(table.len(), o3::depot::capacity::Count::EMPTY);
    assert!(table.is_full());
    assert!(
        Occupied::try_new(&mut table, first)
            .is_err_and(|error| matches!(error.error(), Observation::Retired { .. }))
    );
}

#[test]
fn forget_preserves_storage() {
    let drops = cell::Cell::new(Some(0));
    {
        let value = {
            let mut table = (slab::Store::<Counted<&cell::Cell<Option<usize>>>>::try_new(
                capacity::Count::new(1),
            ))
            .expect("slab must allocate");
            let key =
                (table.insert(Counted(&drops))).expect("slab must retain capacity for this item");
            let entry = Occupied::try_new(&mut table, key)
                .expect("slab key must retain its original slot observation");

            let (slot, value) = entry.take();
            mem::forget(slot);
            assert!(
                Occupied::try_new(&mut table, key)
                    .is_err_and(|error| matches!(error.error(), Observation::Reserved { .. }))
            );
            assert_eq!(table.len(), o3::depot::capacity::Count::EMPTY);
            assert!(table.is_full());
            value
        };
        assert_eq!(value.0.get(), Some(0));
    }
    assert_eq!(drops.get(), Some(1));
}
