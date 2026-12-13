use o3::depot::{
    Bounds,
    arena::slab::key::{Generation, Handle, Parts},
    array::Index,
    capacity::Count,
    index::{Domain, bitmap::Fill, set},
    map,
    queue::indexed::lanes::{Issuer, Position, Table},
};

#[test]
fn retains_pair() {
    let plan = map::Plan::fixed::<2>();
    let set = set::State::<(), usize, 2>::try_new(Domain::from(plan.capacity()), [Fill::Empty; 2])
        .expect("readiness planes");
    assert_eq!(
        Issuer::try_new(map::Plan::fixed::<1>(), &set).err(),
        Some(Bounds {
            index: Count::new(1),
            capacity: 2,
        })
    );
    let issuer = Issuer::try_new(plan, &set).expect("equal extents");
    let table = issuer.try_table::<Handle, (), 1>().expect("stream table");
    let mut table = Issuer::try_pair(table, Count::new(1), Count::new(2))
        .ok()
        .expect("data and messages");
    let key = Handle::from_parts(Parts::new(1, Generation::MIN));
    let ready = Index::at::<0>();
    let (issued, mut position) = Position::entry(&mut table, key).expect("vacant key");
    let vacant = match issued {
        map::Entry::Occupied(_) => None,
        map::Entry::Vacant(slot) => Some(slot),
    }
    .expect("new row");
    vacant.insert(()).move_to_back(ready);
    position.first().vacant().expect("one data slot").append(7);
    position.ready().set(set::Id::at::<1>());
    let (mut entry, mut position) = Position::front(&mut table, ready).expect("ready row");
    let (mut data, mut messages) = position.both();
    assert!(data.vacant().is_none());
    messages.vacant().expect("first message").append(11);
    messages.vacant().expect("second message").append(13);
    assert_eq!(data.pop_front(), Some(7));
    let selected = set::Entry::take_front(&set, set::Id::at::<1>()).expect("marked row");
    assert_eq!(selected.index().raw(), 1);
    entry.idle();
    let (row, mut position) =
        Position::scan(&mut table, [selected.index().raw()].into_iter()).expect("semantic input");
    let (data, mut messages) = position.both();
    assert!(data.is_empty());
    assert_eq!(messages.pop_front(), Some(11));
    messages.clear();
    row.retire();
    assert!(table.as_ref().is_empty());
    let next = Handle::from_parts(Parts::new(
        1,
        Generation::MIN.checked_add(1).expect("next generation"),
    ));
    table.try_vacant(next).expect("reuse row").insert(());
    assert!(Position::occupied(&mut table, key).is_none());
    let cold: Table<Handle, (), 1, &set::State<(), usize, 2>> = table.into();
    assert!(cold.get(next).is_some());

    let table = Table::<Handle, (), 1>::try_new(plan).expect("empty client table");
    let mut calls = table.try_lanes(Count::new(1)).expect("one queue per row");
    calls.try_vacant(key).expect("second seat").insert(());
    calls
        .try_vacant(Handle::from_parts(Parts::new(0, Generation::MIN)))
        .expect("first seat")
        .insert(());
    let (_, issued) = Position::occupied(&mut calls, key).expect("active call");
    issued.lane().vacant().expect("one pending slot").append(19);
    let mut indices = 0..2;
    let (_, first) = Position::scan(&mut calls, &mut indices).expect("first call");
    assert!(first.lane().is_empty());
    let (call, last) = Position::scan(&mut calls, &mut indices).expect("second call");
    call.retire();
    assert_eq!(last.lane().pop_front(), Some(19));
    assert_eq!(calls.as_ref().available(), 1);
}
