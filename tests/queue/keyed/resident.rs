use o3::depot::{arena::linked::fifo, capacity::Count, queue::indexed::keyed};

#[test]
fn retains_active_successor() {
    let mut rows = keyed::Rows::<u8, keyed::Scan>::try_new(Count::new(3), ()).expect("rows");
    let [a, b, c] = [1, 2, 3].map(|value| rows.push(value).expect("slot"));
    assert_eq!(rows.push(4), Err(4));
    for index in [a, b, c] {
        assert_eq!(rows.set_active(index, true), Some(true));
    }
    assert_eq!(rows.set_active(a, true), Some(false));
    assert_eq!(rows.restart(), 3);
    assert!(rows.current().expect("first").advance().is_continue());
    assert_eq!(rows.select(b).expect("indexed").set_active(false), Some(2));
    let mut tail = rows.current().expect("successor");
    assert_eq!(tail.index(), c);
    *tail.get_mut() = 4;
    assert!(tail.advance().is_break());
    assert_eq!(rows.front().expect("head").remove(), 1);
    assert_eq!(*rows.current().expect("tail").get(), 4);
    assert_eq!(rows.select(b).expect("retained").set_active(true), Some(2));
    assert_eq!(rows.front().expect("retained").remove(), 1);
    assert_eq!(rows.front().expect("reused").index(), b);
}

#[test]
fn recycles_batch_credit() {
    let mut rows = keyed::Rows::<u8, keyed::Parts<Vec<u8>, fifo::Fifo>>::try_new(Count::new(2), 3)
        .expect("rows");
    let [a, b] = [1, 2].map(|value| rows.push(value).expect("slot"));
    for index in [a, b] {
        assert_eq!(rows.set_active(index, true), Some(true));
    }
    rows.front().expect("first").move_to_back();
    assert_eq!(rows.front().expect("rotated").index(), b);
    {
        let mut batch = rows.try_batch(Count::new(3)).expect("reserve");
        let (_, mut edit) = batch.edit(a).expect("first");
        edit.try_insert::<[u8]>(vec![6]).expect("gap");
        edit.try_insert::<[u8]>(vec![4]).expect("earlier");
        assert!(edit.take_through::<[u8]>(&[3]).is_none());
        edit.try_push(vec![1]).expect("prefix");
        assert_eq!(edit.try_push(vec![2]).err().expect("full"), [2]);
        let (value, suffix) = edit.take_through::<[u8]>(&[4]).expect("suffix");
        assert_eq!(value, [4]);
        suffix.push_back(value);
        let (_, covered) = edit.take_through::<[u8]>(&[7]).expect("covered");
        covered.recycle();
        let (_, mut peer) = batch.edit(b).expect("second");
        peer.try_insert::<[u8]>(vec![9]).expect("recycled");
    }
    assert!(rows.try_batch(Count::new(1)).is_err());
    let mut gaps = rows.view(b.get()).expect("view").gaps();
    assert_eq!(gaps.next().map(Vec::as_slice), Some([9].as_slice()));
    let mut first = rows.write(a.get()).expect("first");
    assert_eq!(first.pop_front().expect("prefix"), [1]);
    assert_eq!(first.pop_front().expect("suffix"), [4]);
    assert!(first.pop_front().is_none());
    rows.write(b.get()).expect("second").clear();
    drop(rows.try_batch(Count::new(3)).expect("unused"));
    let mut batch = rows.try_batch(Count::new(3)).expect("refunded");
    let (_, mut edit) = batch.edit(a).expect("first");
    edit.try_push(vec![7]).expect("live");
}
