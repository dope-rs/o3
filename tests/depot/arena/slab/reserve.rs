use crate::common;

use std::cell::Cell;

use o3::depot::{
    arena::slab::{
        Store,
        Vacancy::{Full, NoIdentity},
        entries::Interior,
        key::{Handle, Observation},
        raw::{Detached, Occupied, Vacant},
    },
    capacity::Count,
};

#[test]
fn reserved_identity() {
    let slab = Store::<u32, (), 1, 1, Interior>::try_new(Count::new(2)).expect("two identities");
    let [first, second] = [(); 2].map(|_| Vacant::try_from(&slab).expect("reservation"));
    assert_eq!(Vacant::try_from(&slab).err(), Some(Full));
    assert_eq!(slab.remaining(), Count::new(2));
    assert!(slab.is_empty());

    drop(first);
    drop(second.reserve());
    assert_eq!(slab.remaining(), Count::new(1));
    let key = Vacant::try_from(&slab)
        .expect("unissued identity returns")
        .insert(7);
    assert_eq!(Vacant::try_from(&slab).err(), Some(Full));
    let last = Occupied::try_from((&slab, key)).expect("last value");
    assert_eq!(last.remove(), 7);
    assert_eq!(slab.remaining(), Count::EMPTY);
    assert_eq!(Vacant::try_from(&slab).err(), Some(NoIdentity));
}

#[test]
fn remaining_capacity() {
    let empty = Store::<u32, (), 1>::try_new(Count::EMPTY).expect("empty extent");
    assert_eq!(empty.try_ready(), Err(Full));

    let mut slab = Store::<u32, (), 1>::try_new(Count::new(2)).expect("two identities");
    for (value, left) in [(1, 1), (2, 0)] {
        assert_eq!(slab.try_ready(), Ok(()));
        let key = Vacant::try_new(&mut slab).expect("slot").insert(value);
        if left == 0 {
            assert_eq!(slab.try_ready(), Err(Full));
        }
        assert_eq!(slab.remove(key), Some(value));
        assert_eq!(slab.remaining(), Count::new(left));
    }
    assert_eq!(slab.capacity(), 2);
    assert_eq!(slab.try_ready(), Err(NoIdentity));
}

fn cancel_first<const MAX: u32>(slab: &Store<u8, (), MAX, 1, Interior>) -> Handle<(), MAX> {
    let issued = Vacant::try_from(slab).expect("first identity").reserve();
    let key = issued.key();
    assert_eq!(key.generation().get(), 1);
    key
}

#[test]
fn issued_cancel_advances() {
    let slab = Store::<u8, (), 2, 1, Interior>::try_new(Count::new(1)).expect("one slot");
    let stale = cancel_first(&slab);
    let issued = Vacant::try_from(&slab).expect("next identity").reserve();
    let fresh = issued.key();
    assert_eq!(fresh.index(), stale.index());
    let entry = issued.occupy(7);
    assert_eq!(entry.key(), fresh);
    let actual = fresh.generation();
    for key in [fresh, stale] {
        let seen = Observation::Busy { actual, borrow: () };
        assert!(Occupied::try_from((&slab, key)).is_err_and(|e| e.into_parts() == (key, seen)));
    }
    drop(entry);
    let seen = Observation::Generation { actual };
    assert!(Occupied::try_from((&slab, stale)).is_err_and(|e| e.into_parts() == (stale, seen)));
    let current = Occupied::try_from((&slab, fresh)).expect("current identity");
    assert_eq!(*current.get(), 7);
}

#[test]
fn issued_cancel_exhausts() {
    let slab = Store::<u8, (), 1, 1, Interior>::try_new(Count::new(1)).expect("one identity");
    drop(Vacant::try_from(&slab).expect("unissued reservation"));
    cancel_first(&slab);
    assert_eq!(Vacant::try_from(&slab).err(), Some(NoIdentity));
}

#[test]
fn cancels_detached() {
    let drops = Cell::new(Some(0));
    let slab = Store::<common::Counted<_>>::try_new(Count::new(1)).expect("one slot");
    let detached = Vacant::try_reserve(&slab).expect("unissued shared slot");
    let index = detached.index().raw();
    let detached = Detached::new(detached);
    // SAFETY: the detached reservation is returned to its original store.
    drop(unsafe { detached.attach(&slab) });
    let key = Vacant::try_reserve(&slab)
        .expect("returned slot")
        .insert(common::Counted(&drops));
    assert_eq!(key.index(), index);
    assert_eq!(key.generation().get(), 1);
    drop(slab);
    assert_eq!(drops.get(), Some(1));
}

#[test]
fn reverse_tail() {
    let drops = [Cell::new(Some(0)), Cell::new(Some(0))];
    let slab = Store::<_, (), 1, 1, Interior>::try_new(Count::new(2)).expect("two slots");
    let [first, second] = [(); 2].map(|_| Vacant::try_from(&slab).expect("slot").reserve());

    let live = second.occupy(common::Counted(&drops[1]));
    drop(first.occupy(common::Counted(&drops[0])));
    drop(live.remove());
    assert_eq!(drops.each_ref().map(Cell::get), [Some(0), Some(1)]);
    drop(slab);
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}
