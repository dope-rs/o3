pub mod common;

use std::{
    cell::Cell,
    hint, marker,
    mem::{self, MaybeUninit},
    ptr,
};

use common::{Counted, Owner, mem::Pinned};
use o3::{depot::array::raw::Drain, mem::slot};

#[test]
fn splits_field_ownership() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::uninit();
    let owner = slot::raw::Vacant::new(&mut backing).insert((Counted(&drops), Counted(&drops)));
    let fields = (ptr::from_ref(&owner.0), ptr::from_ref(&owner.1));
    let (first, second) = owner.split();
    assert_eq!(fields, (ptr::from_ref(&*first), ptr::from_ref(&*second)));
    let first = first.into_inner();
    drop(second);
    assert_eq!(drops.get(), Some(1));
    drop(first);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn drains_original_array() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::<[Counted<&Cell<Option<usize>>>; 2]>::uninit();
    let base = backing.as_ptr().cast::<()>();
    let mut items = Drain::from(
        slot::raw::Vacant::new(&mut backing).insert([Counted(&drops), Counted(&drops)]),
    );
    assert_eq!(items.as_mut_slice().as_ptr().cast::<()>(), base);
    let first = items.next().expect("first");
    drop(items);
    assert_eq!(drops.get(), Some(1));
    drop(first);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn retains_or_forgets_owner() {
    let drops = Cell::new(Some(0));
    let mut backing = MaybeUninit::<Owner<'_>>::uninit();
    let mut vacant = slot::raw::Vacant::new(&mut backing);
    let pointer = vacant.get_mut().as_mut_ptr();
    unsafe {
        ptr::addr_of_mut!((*pointer).drops).write(Counted(&drops));
        ptr::addr_of_mut!((*pointer).value).write(41);
    }
    let mut occupied = unsafe { vacant.assume_init() };
    occupied.get_mut().value += 1;
    assert_eq!(ptr::from_ref(&*occupied), pointer);
    assert_eq!(occupied.value, 42);
    let (value, mut vacant) = occupied.take();
    assert_eq!(drops.get(), Some(0));
    assert_eq!(vacant.get_mut().as_mut_ptr(), pointer);
    let vacant = vacant
        .insert(Owner {
            drops: Counted(&drops),
            value: 1,
        })
        .into_uninit();
    assert_eq!(drops.get(), Some(0));
    let restored = unsafe { vacant.assume_init() };
    assert_eq!(restored.value, 1);
    mem::forget(restored);
    let replaced = slot::raw::Vacant::new(&mut backing).insert(Owner {
        drops: Counted(&drops),
        value: 2,
    });
    assert_eq!(replaced.value, 2);
    assert_eq!(value.value, 42);
    drop(value);
    assert_eq!(drops.get(), Some(1));
    drop(replaced);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn pins_until_drop() {
    let drops = Cell::new(Some(0));
    let inputs = Cell::new(Some(0));
    let input = Owner {
        drops: Counted(&inputs),
        value: 42,
    };
    let mut backing = MaybeUninit::uninit();
    let result = slot::raw::Vacant::new(&mut backing)
        .insert(Pinned {
            address: Cell::new(ptr::null()),
            drops: Counted(&drops),
            pin: marker::PhantomPinned,
        })
        .with_pin(|value| {
            let input = input;
            value.address.set(ptr::from_ref(value.as_ref().get_ref()));
            assert_eq!(drops.get(), Some(0));
            Err::<(), _>(input.value)
        });
    assert_eq!(result, Err(42));
    assert_eq!(drops.get(), Some(1));
    assert_eq!(inputs.get(), Some(1));
}

#[test]
fn storage_retains_value() {
    use o3::mem::raw::Storage;

    let drops = Cell::new(Some(0));
    let mut storage = Storage::new(7_u8);
    let mut slot = storage.vacant().expect("empty storage").insert(Owner {
        drops: Counted(&drops),
        value: 42,
    });
    let pointer = ptr::from_ref(slot.get());
    slot.get_mut().value = 43;
    assert_eq!(ptr::from_ref(slot.get()), pointer);
    let value = slot.into_mut();
    assert_eq!(ptr::from_ref(&*value), pointer);
    value.value = 44;
    assert_eq!(storage.occupied().expect("borrowed owner").get().value, 44);
    let value = storage.occupied().expect("owner after borrow").take().0;
    assert!(storage.get().is_none());
    assert_eq!(drops.get(), Some(0));
    drop(value);
    assert_eq!(drops.get(), Some(1));

    let (value, vacant) = storage
        .vacant()
        .expect("returned capacity")
        .insert(Owner {
            drops: Counted(&drops),
            value: 47,
        })
        .take();
    let slot = vacant.insert(value);
    assert_eq!(drops.get(), Some(1));
    hint::black_box(slot).clear();
    assert_eq!(*storage.metadata(), 7);
    assert!(storage.get().is_none());
    assert_eq!(drops.get(), Some(2));
    drop(storage);
    assert_eq!(drops.get(), Some(2));
}
