use std::{pin::pin, ptr};

use o3::depot::{arena::slab, arena::slab::raw::Anchored, capacity::Count};

#[test]
fn rollback_before_growth() {
    type Store = slab::Pinned<u8, (), 2, false, 2, slab::Lazy>;
    let mut store = pin!(Store::try_new(Count::new(2)).expect("two slots"));
    drop(Anchored::vacant(store.as_mut()).expect("first reservation"));
    let first = Anchored::vacant(store.as_mut()).expect("returned reservation");
    let (key, value) = first.occupy(7);
    let key = key.parts();
    let retained = ptr::from_ref(value.get());
    drop(value);
    let second = Anchored::vacant(store.as_mut()).expect("second reservation");
    assert_ne!(second.occupy(9).0.index(), key.index());
    assert!(Anchored::vacant(store.as_mut()).is_none());

    let mut entry = Anchored::at(store.as_mut(), key).expect("first slot");
    assert_eq!(*entry.get(), 7);
    assert!(ptr::eq(entry.get(), retained));
    assert!(ptr::eq(entry.value().as_ref().get_ref(), retained));
    *entry.value().get_mut() = 13;
    assert_eq!(*entry.get(), 13);
    entry.discard();
    assert!(Anchored::at(store.as_mut(), key).is_none());
    let vacant = Anchored::vacant(store.as_mut()).expect("discarded slot");
    let next = vacant.occupy(11).0.parts();
    assert_eq!(next.index(), key.index());
    assert_eq!(next.generation().get(), key.generation().get() + 1);
    assert!(Anchored::at(store.as_mut(), key).is_none());
    let entry = Anchored::at(store.as_mut(), next).expect("live slot");
    assert_eq!(*entry.get(), 11);
    entry.discard();
    assert!(Anchored::at(store.as_mut(), next).is_none());
    assert!(Anchored::vacant(store.as_mut()).is_none());
}
