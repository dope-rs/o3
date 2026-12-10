pub mod common;

use std::{pin::pin, ptr};

use common::depot::arena::slab::external::Occupy as _;

use o3::depot::{self, arena::slab, capacity::Count, index::Initialized};

#[test]
fn rollback_before_growth() {
    type Store = slab::Pinned<u8, (), 2, false, 2, slab::Lazy>;
    let mut store = pin!(Store::try_new(Count::new(2)).expect("two slots"));
    let first = slab::raw::Anchored::vacant(store.as_mut()).expect("first reservation");
    let index = first.index();
    drop(first);

    let first = slab::raw::Anchored::vacant(store.as_mut()).expect("returned reservation");
    assert_eq!(first.index(), index);
    let (key, value) = first.occupy(7);
    let retained = ptr::from_ref(value.into_value().as_ref().get_ref());
    let second = slab::raw::Anchored::vacant(store.as_mut()).expect("second reservation");
    assert_ne!(second.index(), index);
    second.insert(9);
    // SAFETY: this index remains occupied in this exact owner across the second slot's growth.
    let live =
        unsafe { depot::raw::Proof::<_, Initialized<()>>::new((store.as_ref().get_ref(), index)) };
    let value = live.into();
    assert_eq!(*value, 7);
    assert!(ptr::eq(value, retained));
    assert!(slab::raw::Anchored::vacant(store.as_mut()).is_none());

    // SAFETY: the same initialized index remains under this owner's exclusive pinned loan.
    let live = unsafe { depot::raw::Proof::<_, Initialized<()>>::new((store.as_mut(), index)) };
    let mut entry = live.into();
    assert!(ptr::eq(entry.value().as_ref().get_ref(), retained));
    *entry.value().get_mut() = 13;
    assert_eq!(*entry.get(), 13);
    entry.discard();
    assert!(slab::raw::Anchored::at(store.as_mut(), key.parts()).is_none());
    let vacant = slab::raw::Anchored::vacant(store.as_mut()).expect("discarded slot");
    assert_eq!(vacant.index(), index);
    let next = vacant.insert(11);
    assert_eq!(next.generation().get(), key.generation().get() + 1);
    assert!(slab::raw::Anchored::at(store.as_mut(), key.parts()).is_none());
    let entry = slab::raw::Anchored::at(store.as_mut(), next.parts()).expect("live slot");
    assert_eq!(*entry.get(), 11);
    entry.discard();
    assert!(slab::raw::Anchored::at(store.as_mut(), next.parts()).is_none());
    assert!(slab::raw::Anchored::vacant(store.as_mut()).is_none());
}
