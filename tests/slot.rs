#[test]
fn option() {
    use o3::store::slot::{Entry, Evict};
    use std::rc::Rc;

    let item = Rc::new(());
    let mut cell = Some(item.clone());
    let Entry::Occupied(seat) = Entry::at(&mut cell) else {
        panic!("filled")
    };
    let mut seat = seat.clear().insert(item.clone());
    assert!(Rc::ptr_eq(seat.get_mut(), &item));
    assert_eq!(Rc::strong_count(&item), 2);
    let Evict { value, place } = seat.take();
    place.insert(value).clear().insert(item.clone());
    assert_eq!(Rc::strong_count(&item), 2);
    let Entry::Occupied(seat) = Entry::at(&mut cell) else {
        panic!("filled")
    };
    assert!(Rc::ptr_eq(seat.into_mut(), &item));
    cell = None;
    assert!(matches!(Entry::at(&mut cell), Entry::Vacant(_)));
    assert_eq!(Rc::strong_count(&item), 1);
}

#[test]
fn ordinal() {
    use o3::{proof::range::Fitted, store::slot::Ordinal as _};

    let mut cells = [1, 2, 3];
    *(&mut cells).at(Fitted::fixed::<3>()) += 4;
    assert_eq!((&cells).at(Fitted::fixed::<3>()), &7);
    assert_eq!((&cells).at(Fitted::fixed::<1>()), &1);
}
