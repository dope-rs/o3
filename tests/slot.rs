use o3::store::slot;
use std::rc;

#[test]
fn option() {
    use o3::store::slot::{Entry, Evict};
    let item = rc::Rc::new(());
    let mut cell = Some(item.clone());
    let Entry::Occupied(seat) = Entry::at(&mut cell) else {
        panic!("filled")
    };
    let mut seat = seat.clear().insert(item.clone());
    assert!(rc::Rc::ptr_eq(seat.get_mut(), &item));
    assert_eq!(rc::Rc::strong_count(&item), 2);
    let Evict { value, place } = seat.take();
    place.insert(value).clear().insert(item.clone());
    assert_eq!(rc::Rc::strong_count(&item), 2);
    let Entry::Occupied(seat) = Entry::at(&mut cell) else {
        panic!("filled")
    };
    assert!(rc::Rc::ptr_eq(seat.into_mut(), &item));
    cell = None;
    assert!(matches!(Entry::at(&mut cell), Entry::Vacant(_)));
    assert_eq!(rc::Rc::strong_count(&item), 1);
}

/// one place, one guest after the other: each is dropped once, and what stays never moves
#[test]
fn lodge() {
    let (keep, guest) = (rc::Rc::new(()), rc::Rc::new(()));
    let mut empty = slot::Lodge::new([Some(keep.clone()), None]);
    let place = &raw const empty.keep;
    for _ in 0..3 {
        let mut held = empty.write((7, guest.clone()));
        assert_eq!((held.guest.0, rc::Rc::strong_count(&guest)), (7, 2));
        assert_eq!(&raw const held.keep, place);
        held.keep.swap(0, 1);
        let ((seven, one), next) = held.take();
        assert!(seven == 7 && rc::Rc::ptr_eq(&one, &guest));
        empty = next;
        assert_eq!(empty.keep.iter().flatten().count(), 1);
    }
    assert_eq!(rc::Rc::strong_count(&guest), 1);
    drop(empty.write((1, guest.clone())));
    assert_eq!([keep, guest].map(|one| rc::Rc::strong_count(&one)), [1; 2]);
}

/// nothing beside its two parts, on a line of its own
#[test]
fn line() {
    use std::mem::{MaybeUninit, offset_of};
    type Held<G> = slot::Lodge<G, [u8; 48]>;
    assert_eq!(size_of::<Held<(u64, u8)>>(), 64);
    assert_eq!(size_of::<Held<MaybeUninit<(u64, u8)>>>(), 64);
    assert_eq!(align_of::<Held<u8>>(), 64);
    assert_eq!(offset_of!(Held<(u64, u8)>, keep), 16);
}

#[test]
fn ordinal() {
    use o3::{proof::range::Fitted, store::slot::Ordinal as _};

    let mut cells = [1, 2, 3];
    *(&mut cells).at(Fitted::fixed::<3>()) += 4;
    assert_eq!((&cells).at(Fitted::fixed::<3>()), &7);
    assert_eq!((&cells).at(Fitted::fixed::<1>()), &1);
}
