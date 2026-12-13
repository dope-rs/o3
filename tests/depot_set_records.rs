use std::{cell::Cell, ptr};

use o3::{
    alloc,
    depot::{capacity::Count, index::set},
};

#[test]
fn tracks_pairs() {
    type Records = set::Pairs<Cell<u32>, 2>;
    assert!(matches!(
        Records::try_new(Count::MAX),
        Err(alloc::Error::Overflow)
    ));
    assert!(
        Records::try_new(Count::EMPTY)
            .expect("empty")
            .rev_pair(0)
            .is_none()
    );
    let pairs = Records::try_new(Count::new(33)).expect("pairs");
    let pending = set::Id::at::<0>();
    let planned = set::Id::at::<1>();
    assert!(pairs.rev_pair(33).is_none());
    let last = pairs.rev_pair(0).expect("last");
    let (value, row) = last.entry(true);
    assert_eq!(row.index().raw(), 65);
    value.set(7);
    row.set(pending);
    let (_, first) = last.entry(false);
    first.set(planned);
    pairs
        .rev_pair(1)
        .expect("second")
        .entry(true)
        .1
        .set(pending);
    assert_eq!(pairs.find(pending, 0).expect("pending").1.index().raw(), 63);
    let (found, _) = pairs.take_from(pending, 64).expect("last");
    assert!(ptr::eq(found, value));
    assert_eq!(found.get(), 7);
    assert!(pairs.find(pending, 64).is_none());
    assert_eq!(pairs.find(planned, 0).expect("planned").1.index().raw(), 64);
}
