use o3::depot::{
    arena::slab::{self, Store, key},
    capacity::Count,
};

#[test]
fn reserved_identity() {
    let slab = slab::Cell::<u32, (), 1>::try_new(Count::new(2)).expect("two identities");
    let first = slab.try_vacancy().expect("first reservation");
    let second = slab.try_vacancy().expect("second reservation");
    assert!(matches!(slab.try_vacancy(), Err(slab::Vacancy::Full)));
    assert_eq!(slab.remaining(), Count::new(2));
    assert!(slab.is_empty());

    drop(first);
    drop(second.reserve());
    assert_eq!(slab.remaining(), Count::new(1));
    let key = slab
        .try_vacancy()
        .expect("unissued identity returns")
        .insert(7);
    assert!(matches!(slab.try_vacancy(), Err(slab::Vacancy::Full)));
    assert_eq!(slab.try_entry(key).expect("last value").remove(), 7);
    assert_eq!(slab.remaining(), Count::EMPTY);
    assert!(matches!(
        slab.try_vacancy(),
        Err(slab::Vacancy::IdentityExhausted)
    ));
}

#[test]
fn remaining_capacity() {
    let empty = Store::<u32, (), 1>::try_new(Count::EMPTY).expect("empty extent");
    assert_eq!(empty.try_ready(), Err(slab::Vacancy::Full));

    let mut slab = Store::<u32, (), 1>::try_new(Count::new(2)).expect("two identities");
    let first = slab::raw::Vacant::try_new(&mut slab)
        .expect("first slot")
        .insert(1);
    assert_eq!(slab.remove(first), Some(1));
    assert_eq!(slab.remaining(), Count::new(1));
    assert_eq!(slab.try_ready(), Ok(()));
    let last = slab::raw::Vacant::try_new(&mut slab)
        .expect("remaining slot")
        .insert(2);
    assert_eq!(slab.try_ready(), Err(slab::Vacancy::Full));
    assert_eq!(slab.remove(last), Some(2));
    assert_eq!(slab.capacity(), 2);
    assert_eq!(slab.remaining(), Count::EMPTY);
    assert_eq!(slab.try_ready(), Err(slab::Vacancy::IdentityExhausted));
}

#[test]
fn issued_cancel_advances() {
    let slab = slab::Cell::<u8, (), 2>::try_new(Count::new(1)).expect("one slot");
    let issued = slab.try_vacancy().expect("first identity").reserve();
    let stale = issued.key();
    drop(issued);

    let issued = slab.try_vacancy().expect("next identity").reserve();
    let fresh = issued.key();
    assert_eq!(fresh.index(), stale.index());
    let entry = issued.occupy(7);
    assert_eq!(entry.key(), fresh);
    let actual = fresh.generation();
    let busy = slab.try_entry(fresh).err().expect("borrowed slot");
    assert_eq!(
        busy.into_parts(),
        (fresh, key::Observation::Busy { actual, borrow: () })
    );
    drop(entry);
    let seen = key::Observation::Generation { actual };
    assert!(
        slab.try_entry(stale)
            .is_err_and(|error| error.into_parts() == (stale, seen))
    );
    assert_eq!(*slab.try_entry(fresh).expect("current identity").get(), 7);
}

#[test]
fn issued_cancel_exhausts() {
    let slab = slab::Cell::<u8, (), 1>::try_new(Count::new(1)).expect("one identity");
    drop(slab.try_vacancy().expect("unissued reservation"));
    let issued = slab.try_vacancy().expect("unspent identity").reserve();
    assert_eq!(issued.key().generation().get(), 1);
    drop(issued);
    assert!(matches!(
        slab.try_vacancy(),
        Err(slab::Vacancy::IdentityExhausted)
    ));
}
