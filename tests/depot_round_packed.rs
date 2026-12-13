use std::num::NonZero;

use o3::{
    alloc,
    base::num::bounded,
    depot::queue::round::set::{Membership, Packed},
};

type Label = bounded::raw::U32<0, 3>;

const HELD: Label = Label::exact::<0>();
const WAIT: Label = Label::exact::<3>();

#[test]
fn packed_membership() {
    let mut ring = Packed::try_new(NonZero::new(3).expect("extent"), 7u32).expect("ring");
    assert_eq!(ring.capacity(), 3);
    assert!(ring.get(3).is_none());
    for index in 0..3 {
        assert_eq!(ring.reserve(HELD), Some((index, 7)));
        let Some((7, Membership::Detached(HELD, ticket))) = ring.get(usize::from(index)) else {
            panic!("detached");
        };
        ticket.enqueue();
    }
    assert_eq!(ring.reserve(HELD), None);
    let Some((7, Membership::Queued(mut middle))) = ring.get(1) else {
        panic!("linked");
    };
    middle.set(9);
    middle.recycle(false);
    assert!(matches!(ring.get(1), Some((9, Membership::Free))));
    assert_eq!(ring.front().expect("head").0, 0);
    let (index, value, head) = ring.front().expect("retry");
    assert_eq!((index, value), (0, 7));
    head.remove(WAIT);
    let Some((7, Membership::Detached(WAIT, pending))) = ring.get(0) else {
        panic!("waiting");
    };
    pending.recycle(true);
    assert_eq!(ring.reserve(HELD), Some((0, 7)));
    assert_eq!(ring.reserve(HELD), Some((1, 9)));
    let (index, _, head) = ring.front().expect("last");
    assert_eq!(index, 2);
    head.remove(WAIT);
    assert!(ring.is_empty());
}

#[test]
fn packed_scan() {
    let mut ring = Packed::try_new(NonZero::<u16>::MIN, 0u32).expect("one");
    assert_eq!(ring.reserve(HELD), Some((0, 0)));
    ring.scan();
    ring.scan();
    ring.scan();
    let Some(Membership::Detached(HELD, entry)) = ring.step() else {
        panic!("first");
    };
    entry.mark(WAIT);
    let Some(Membership::Detached(WAIT, entry)) = ring.step() else {
        panic!("replay");
    };
    entry.enqueue();
    assert!(ring.step().is_none());
    assert!(!ring.is_empty());
    let Some((_, Membership::Queued(ticket))) = ring.get(0) else {
        panic!("ready");
    };
    ticket.recycle(false);
    assert!(ring.is_empty());
    assert_eq!(ring.reserve(HELD), Some((0, 0)));

    let limit = Packed::<u32>::LIMIT as u16;
    let mut full = Packed::try_new(NonZero::new(limit).expect("extent"), 0u32).expect("full");
    assert_eq!(full.reserve(HELD), Some((0, 0)));
    let Some((_, Membership::Detached(_, ticket))) = full.get(0) else {
        panic!("detached");
    };
    ticket.recycle(true);
    assert_eq!(full.reserve(HELD), Some((0, 0)));
    assert_eq!(full.reserve(HELD), Some((1, 0)));
    assert!(matches!(
        Packed::try_new(NonZero::new(limit + 1).expect("excess"), 0u32),
        Err(alloc::Error::Overflow)
    ));
}
