use o3::depot::{array::Index, capacity, queue::indexed::fifo};

#[test]
fn reuses_after_detach() {
    let mut rows =
        fifo::Issued::<u8, 2, 3, 1>::try_grouped::<2, _>(capacity::Limit::<2>::fixed::<2>())
            .expect("rows");
    let fresh = rows.front().expect("fresh");
    let slot = rows.reserve(fresh).expect("first");
    let first = slot.index();
    slot.release();

    let row = rows
        .reserve(rows.front().expect("room"))
        .expect("next")
        .insert(1);
    let second = row.index();
    assert_ne!(first, second);
    assert_eq!(row.rotate::<0>(), fifo::Membership::Detached);
    assert!(rows.reserve(fresh).is_none());
    let row = rows
        .reserve(rows.front().expect("recycled"))
        .expect("reuse")
        .insert(2);
    assert_eq!((row.index(), row.epoch()), (first, 1));
    row.sync::<0>(true);
    row.sync::<1>(true);
    assert!(rows.front().is_none());

    let row = rows.resident(second).expect("second");
    assert_eq!(row.rotate::<0>(), fifo::Membership::Linked);
    assert_eq!(*rows.head::<0>().expect("peek").get(), 2);
    rows.resident(first).expect("first").retire();
    assert!(rows.head::<1>().is_none());
    let row = rows.head::<0>().expect("remaining").pop_resident();
    assert_eq!(*row.get(), 1);
    assert!(rows.get(first).is_none());
    let mut scan = rows.scan(0, u32::MAX);
    assert_eq!(scan.next(), Some(None));
    assert_eq!(scan.next(), Some(Some((second, 0, &1))));
    assert_eq!(scan.next(), None);
}

#[test]
fn replaces_one_member() {
    let slots = capacity::Limit::<65536>::fixed::<2>();
    let mut rows = fifo::Issued::<u8, 2, 3, 9>::try_grouped::<2, _>(slots).expect("rows");
    let local = Index::at::<0>();
    let alias = Index::at::<8>();
    let mut row = rows
        .reserve(rows.front().expect("fresh"))
        .expect("first")
        .insert(10);
    let first = row.index();
    row.replace(local, Some(1));
    row.replace(alias, Some(5));
    let mut row = rows
        .reserve(rows.front().expect("room"))
        .expect("second")
        .insert(20);
    let second = row.index();
    row.replace(local, Some(9));
    assert!(row.entries().bucket(1).eq([
        (second, 0, local, &20),
        (first, 0, alias, &10),
        (first, 0, local, &10),
    ]));
    rows.resident(first).expect("first").replace(alias, Some(2));
    assert!(
        rows.bucket(1)
            .eq([(second, 0, local, &20), (first, 0, local, &10)])
    );
    assert!(rows.bucket(2).eq([(first, 0, alias, &10)]));
    rows.resident(second).expect("second").replace(local, None);
    assert!(rows.bucket(1).eq([(first, 0, local, &10)]));
    rows.resident(first).expect("first").retire();
    let mut row = rows
        .reserve(rows.front().expect("free"))
        .expect("reuse")
        .insert(30);
    row.replace(alias, Some(1));
    assert!(rows.bucket(1).eq([(first, 1, alias, &30)]));
    assert!(rows.bucket(2).next().is_none());
}
