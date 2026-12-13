use o3::depot::{array::copy, capacity, queue::indexed::fifo};

#[test]
fn detaches_distinct_picks() {
    let mut rows =
        fifo::Issued::<u8, 2, 3, 1>::try_grouped::<2, _>(capacity::Limit::<4>::fixed::<4>())
            .expect("rows");
    for value in 1..=4 {
        let front = rows.front().expect("space");
        let row = rows.reserve(front).expect("vacancy").insert(value);
        row.sync::<0>(true);
        row.sync::<1>(true);
    }

    let mut picks = copy::Vec::<_, 2>::new();
    let head = rows.head::<0>().expect("head");
    let mut scan = head.batch(&mut picks, 9);
    assert_eq!(*scan.candidate().expect("second").get(), 2);
    let head = scan.cancel();
    assert_eq!(*head.get(), 1);
    let mut scan = head.batch(&mut picks, 10);
    assert_eq!(*scan.candidate().expect("skipped").get(), 2);
    assert_eq!(scan.candidate().expect("third").pick(30), Some(2));
    assert_eq!(scan.candidate().expect("last").pick(40), None);
    assert!(scan.candidate().is_none());
    let mut picked = scan.select();
    *picked.detach().expect("first") += 1;
    *picked.detach().expect("third") += 1;
    assert!(picked.detach().is_none());
    let first = picked.first();
    let mut entries = picked.into_rows();
    let (index, epoch, tag, value) = entries.take().expect("first loan");
    assert_eq!(first, (index, epoch));
    *value += tag;
    let (_, _, tag, value) = entries.take().expect("third loan");
    *value += tag;
    assert!(entries.take().is_none());
    assert_eq!(picks.len(), 2);
    for value in [2, 4] {
        let row = rows.head::<0>().expect("remaining").pop_resident();
        assert_eq!(*row.get(), value);
    }
    assert!(rows.head::<0>().is_none());
    for value in [12, 2, 34, 4] {
        let row = rows.head::<1>().expect("other plane").pop_resident();
        assert_eq!(*row.get(), value);
    }
}
