pub mod common;

use common::depot::arena::slab::external::Slots;
use o3::{
    base::num,
    depot::{
        arena::slab::{
            Vacancy,
            external::{Exclusive, errors::Lookup},
            key::Generation,
        },
        capacity::Count,
    },
};
use std::fmt::Debug;

#[test]
fn wraps_physical_epoch() {
    let slab = Slots::<u32, Generation<3>>::try_new(Count::new(1))
        .expect("one physical generation remains recyclable");
    let mut key = slab.vacancy_at(0).expect("initial vacancy").insert(1);
    for epoch in 2..=3 {
        let old = key;
        let entry = slab.try_entry(key).expect("current logical identity");
        let value = entry.remove();
        let vacant = slab
            .vacancy_at(0)
            .expect("next logical identity survives physical wrap");
        assert_eq!(vacant.key().index(), old.index());
        assert_eq!(vacant.key().generation().get(), epoch);
        key = vacant.insert(value + 1);
        assert!(matches!(
            slab.try_entry(old),
            Err(Lookup::Generation { key: stale, actual })
                if stale == old && actual.get() == epoch
        ));
    }
    let value = slab.try_entry(key).expect("last identity").remove();
    assert_eq!(value, 3);
    assert!(slab.is_empty());
    assert!(matches!(slab.vacancy_at(0), Err(Vacancy::NoIdentity)));
}

#[test]
fn exhausts_numeric_keys() {
    fn exhaust<G: num::Step + Debug>(cancel: bool) -> [G; 2] {
        let mut slots = Exclusive::<u32, G>::try_new(Count::new(1)).expect("one slot");
        let first = slots.try_grant().expect("first identity").reserve();
        let old = first.key();
        if cancel {
            drop(first);
        } else {
            first.stage(10).publish();
            assert_eq!(slots.try_occupied(old).expect("first").remove(), 10);
        }
        let last = slots.try_grant().expect("last identity").reserve();
        let current = last.key();
        assert_eq!(old.index(), current.index());
        last.stage(20).publish();
        assert_eq!(slots.get(old), None);
        assert_eq!(slots.get(current), Some(&20));
        assert_eq!(slots.try_occupied(current).expect("last").remove(), 20);
        for _ in 0..2 {
            assert!(matches!(slots.try_grant(), Err(Vacancy::NoIdentity)));
        }
        [old.generation(), current.generation()]
    }

    let [zero, one] = exhaust::<num::Generation<1>>(false);
    assert_eq!((zero.get(), one.get()), (0, 1));
    for cancel in [false, true] {
        let [first, last] = exhaust::<num::Epoch<2>>(cancel);
        assert_eq!((first.get().get(), last.get().get()), (1, 2));
        assert_eq!(first.checked_add(1), Some(last));
    }
    assert_eq!(size_of::<Option<num::Epoch<2>>>(), size_of::<u64>());
}

#[test]
fn wide_epoch_last() {
    let last = num::Epoch::INITIAL
        .checked_add(u64::MAX - 1)
        .expect("maximum epoch");
    assert_eq!(last.get().get(), u64::MAX);
    assert_eq!(<num::Epoch as num::Step>::next(last), None);
}
