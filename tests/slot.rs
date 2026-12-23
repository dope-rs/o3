#[test]
fn option() {
    use o3::store::slot::{Evict, Hollow, Occupy};
    use std::rc::Rc;

    let item = Rc::new(());
    let mut cell = Some(item.clone());
    let mut seat = Hollow::vacate(&mut cell).insert(item.clone());
    assert!(Rc::ptr_eq(seat.get_mut(), &item));
    assert_eq!(Rc::strong_count(&item), 2);
    let Evict { value, place } = seat.take();
    place.insert(value).clear().insert(item.clone());
    assert_eq!(Rc::strong_count(&item), 2);
    let Occupy::Ripe(seat) = Occupy::at(&mut cell) else {
        panic!("filled")
    };
    assert!(Rc::ptr_eq(seat.into_mut(), &item));
    cell = None;
    assert!(matches!(Occupy::at(&mut cell), Occupy::Bare(_)));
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
