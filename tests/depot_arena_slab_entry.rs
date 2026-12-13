pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, mem};

use common::{Counted, alloc::system::Tracker};
use o3::depot::arena::slab::entries::Interior;
use o3::depot::{
    arena::slab::{
        self, external,
        key::{self, Generation, Observation},
        lookup,
        raw::Occupied,
    },
    capacity::Count,
};

#[test]
fn observes_physical_slots() {
    let capacity = Count::new(1);
    let mut table = slab::Store::<u64, (), 2>::try_new(capacity).expect("one slot");
    for (index, error) in [
        (1, lookup::Error::Index { index: 1, capacity }),
        (0, lookup::Error::Free { index: 0 }),
    ] {
        assert_eq!(Occupied::try_at(&mut table, index).err(), Some(error));
    }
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
    for taken in [false, true] {
        let drops = Cell::new(Some(0));
        let mut table = slab::Store::<_>::try_new(Count::new(1)).expect("one slot");
        let actual = Generation::MIN;
        let key = key::Handle::from_parts(key::Parts::new(0, actual));
        let value = if taken {
            assert_eq!(table.insert(Counted(&drops)).expect("fresh"), key);
            let (slot, value) = Occupied::try_new(&mut table, key).expect("live").take();
            mem::forget(slot);
            Some(value)
        } else {
            mem::forget(slab::raw::Vacant::try_new(&mut table).expect("fresh"));
            None
        };
        let error = Occupied::try_new(&mut table, key).err().expect("reserved");
        assert_eq!(error.into_parts(), (key, Observation::Reserved { actual }));
        assert_eq!(
            Occupied::try_at(&mut table, 0).err(),
            Some(lookup::Error::Reserved { index: 0 })
        );
        assert_eq!(table.len(), Count::EMPTY);
        assert!(table.is_full());
        drop(table);
        assert_eq!(drops.get(), Some(0));
        drop(value);
        assert_eq!(drops.get(), Some(usize::from(taken)));
    }
}

#[test]
fn drops_forgotten() {
    let count = Cell::new(Some(0));
    {
        let table = slab::Store::<_, (), { u32::MAX }, 1, Interior>::try_new(Count::new(3))
            .expect("slab allocation");
        let vacancy = slab::raw::Vacant::try_from(&table).expect("vacancy");
        mem::forget(vacancy.stage(Counted(&count)));
        let vacancy = slab::raw::Vacant::try_from(&table).expect("second insertion");
        let key = vacancy.insert(Counted(&count));
        let entry = (table.entry(key.parts())).expect("the published generation is removable");
        entry.discard();
        assert_eq!(count.get(), Some(1));
    }
    assert_eq!(count.get(), Some(2));
}

#[test]
fn drops_abandoned_stage() {
    let drops = Cell::new(Some(0));
    let mut slab = external::Exclusive::<(_, usize), Generation<255>>::try_new(Count::new(1))
        .expect("one slot");
    {
        let grant = slab.try_grant().expect("fresh");
        let staged = grant.reserve().stage((Counted(&drops), 19));
        assert_eq!(staged.get().1, 19);
    }
    assert_eq!(drops.get(), Some(1));
    assert_eq!(slab.len(), Count::EMPTY);
    let key = {
        let vacant = slab.try_grant().expect("recycled").reserve();
        let key = vacant.key();
        let mut staged = vacant.stage((Counted(&drops), 11));
        assert_eq!(staged.get().1, 11);
        staged.get_mut().1 = 13;
        let size = mem::size_of_val(&staged);
        let occupied = staged.commit();
        assert_eq!(mem::size_of_val(&occupied), size);
        assert_eq!(occupied.get().1, 13);
        key
    };
    assert_eq!(slab.get(key).expect("live").1, 13);
    assert_eq!(slab.try_occupied(key).expect("live").remove().1, 13);
    let vacant = slab.try_grant().expect("removed").reserve();
    assert_eq!(vacant.stage((Counted(&drops), 17)).commit().remove().1, 17);
    assert_eq!(slab.len(), Count::EMPTY);
    assert_eq!(drops.get(), Some(3));
}

#[test]
fn restores_exact_identity() {
    let mut table = slab::Store::<u64>::try_new(Count::new(3)).expect("three slots");
    let [first, middle, last] = [11, 23, 37].map(|v| table.insert(v).expect("fresh"));
    {
        let entry = Occupied::try_new(&mut table, middle)
            .expect("slab key must retain its original slot observation");

        let (entry, prior) = Tracker::assert_idle(|| {
            let (slot, prior) = entry.take();
            (slot.occupy(prior + 1), prior)
        });
        assert_eq!(prior, 23);
        assert!((entry.key()) == (middle));
        assert_eq!(*entry.get(), 24);
    }
    assert_eq!(table.len(), Count::new(3));
    for (key, value) in [(first, 11), (last, 37), (middle, 24)] {
        assert_eq!(table.remove(key), Some(value));
    }
    assert_eq!(table.len(), Count::EMPTY);
}

#[test]
fn drop_retires_identity() {
    let drops = Cell::new(Some(0));
    let mut table = slab::Store::<_, (), 2>::try_new(Count::new(1)).expect("one slot");
    let first = table.insert(Counted(&drops)).expect("first");
    let last = {
        let value = Occupied::try_new(&mut table, first)
            .expect("slab key must retain its original slot observation")
            .remove();
        assert_eq!(value.0.get(), Some(0));
        assert!(Occupied::try_new(&mut table, first).is_err());
        table.insert(Counted(&drops)).expect("recycled")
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
    assert_eq!(table.len(), Count::EMPTY);
    assert!(table.is_full());
    assert!(
        Occupied::try_new(&mut table, first)
            .is_err_and(|error| matches!(error.error(), Observation::Retired { .. }))
    );
}
