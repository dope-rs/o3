use std::num::NonZero;

use o3::depot::{
    arena::linked::{Record, Stacks},
    array::Index,
    capacity::{Count, Reason},
};

#[test]
fn owns_stacks() -> Result<(), Reason> {
    type Store = Stacks<u32, u16, u8, u16, 2>;
    assert_eq!(size_of::<Store>(), 10 * size_of::<usize>());
    assert_eq!(size_of::<Record<[u64; 4], u32>>(), 40);
    let mut store = Store::new([Count::new(2), Count::new(1)], 4, 4);
    let a = Index::at::<0>();
    let b = Index::at::<1>();
    let floor = NonZero::<u32>::MIN;
    assert!(matches!(store.reserve(a, [2, 5], floor), Err(Reason::Full)));
    assert_eq!(store.resident(), 0);

    for demand in [[0, 0], [1, 0], [0, 1]] {
        let old = store.resident();
        let _ = store.reserve(a, demand, floor)?;
        assert!(store.resident() > old);
    }

    for (lane, data, meta, first, second) in [(a, 1, 10, 11, 12), (b, 2, 20, 21, 22)] {
        let mut staged = store.reserve(lane, [1, 1], floor)?.insert(data, meta);
        staged.first().push(first).expect("first");
        staged.second().push(second).expect("second");
        if lane == a {
            staged.publish();
        }
    }
    assert!(store.rings()[1].is_empty());
    assert_eq!(store.available(), (3, 3));

    let old = store.resident();
    assert!(matches!(
        store.reserve(b, [2, u16::MAX], floor),
        Err(Reason::Full)
    ));
    assert_eq!(store.resident(), old);
    let reserved = store.reserve(b, [3, 3], floor)?;
    assert_eq!(reserved.rings()[0].edge::<false>().expect("other").data, 1);
    let mut sent = reserved.insert(3, 30);
    for n in 1..=3 {
        sent.first().push(n).expect("first");
        sent.second().push(30 + u16::from(n)).expect("second");
    }
    assert_eq!(sent.first().push(4), Err(4));
    sent.publish();
    assert!(store.resident() > old);
    assert_eq!(store.available(), (0, 0));
    store.reserve(a, [0, 0], floor)?.insert(4, 40).publish();

    let mut scan = store.scan::<false>(b);
    let mut entry = scan.entry().expect("record");
    *entry.get_mut().1 += 1;
    {
        let (record, mut first, second) = entry.detach();
        assert_eq!((record.data, record.meta), (3, 31));
        assert_eq!(first.next(), Some(3));
        assert!(second.eq([33, 32, 31]));
    }
    assert_eq!(scan.finish(), 1);
    assert_eq!(store.available(), (3, 3));

    let mut scan = store.scan::<true>(a);
    scan.entry().expect("bare").keep();
    {
        let (record, first, second) = scan.entry().expect("first").detach();
        assert_eq!(record.data, 1);
        assert!(first.eq([11]));
        assert!(second.eq([12]));
    }
    assert_eq!(scan.finish(), 1);
    assert_eq!(store.available(), (4, 4));
    let resident = store.resident();
    let mut next = store.reserve(b, [4, 4], floor)?.insert(5, 50);
    for n in 0..4 {
        next.first().push(n).expect("reused first");
        next.second().push(u16::from(n)).expect("reused second");
    }
    next.publish();
    assert_eq!(store.resident(), resident);
    Ok(())
}
