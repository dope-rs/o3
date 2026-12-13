use crate::common::depot::queue::indexed::Shifted;
use o3::depot::{
    array::Index,
    map,
    queue::{indexed::lanes, links},
};
use std::{cell::Cell, iter};

#[test]
fn front_member() {
    let plan = map::Plan::new(2).expect("capacity");
    let rows = [Cell::new(0), Cell::new(1)];
    let mut table = lanes::Table::<Shifted<1>, u32, 1>::try_new(plan).expect("table");
    for (row, value) in rows.iter().zip([111, 222]) {
        table
            .try_vacant(Shifted(Some(row)))
            .expect("vacant")
            .insert(value);
    }

    let lane = Index::<1>::at::<0>();
    table.scan(iter::once(0)).expect("row 0").move_to_back(lane);

    let mut front = table.front(lane).expect("front");
    assert_eq!(*front.get_mut(), 111, "lane front is not the lane's member");
}

#[test]
fn front_bounds() {
    let plan = map::Plan::new(1).expect("capacity");
    let row = Cell::new(0);
    let mut table = lanes::Table::<Shifted<1000>, u32, 1>::try_new(plan).expect("table");
    let vacant = table.try_vacant(Shifted(Some(&row))).expect("vacant");
    row.set(1000);
    assert_eq!(links::Index::from(&vacant).get(), 0);
    let mut original = vacant.insert(111);
    let lane = Index::<1>::at::<0>();
    original.move_to_back(lane);
    original.idle();
    table.scan(iter::once(0)).expect("row 0").move_to_back(lane);

    let mut front = table.front(lane).expect("front");
    assert_eq!(links::Index::from(&front).get(), 0);
    assert_eq!(*front.get_mut(), 111);
    front.idle();
    assert!(table.is_vacant(lane));
}
