use o3::depot::{self, capacity, queue::indexed::fifo};

#[test]
fn splices_tapes() {
    let empty = fifo::raw::Pool::try_new(0, (0_u8, 0_u64)).expect("empty");
    assert_eq!(empty.chain().try_push(1, 1), Err(capacity::Full));

    let pool = fifo::raw::Pool::try_new(3, (0_u8, 0_u64)).expect("pool");
    let mut one = pool.chain();
    let mut two = pool.chain();
    one.try_push(1, 10).expect("first");
    two.try_push(2, 20).expect("other");
    one.try_push(3, 30).expect("last");
    assert_eq!(one.try_push(4, 40), Err(capacity::Full));
    let one = one.bind(String::from("value"));
    let mut reader = one.cursor().with_state(2_u32);
    let saved = reader;
    let (tag, value) = reader.shift().expect("row");
    assert_eq!((tag, value.replace(11)), (1, 10));
    assert_eq!(reader.payload(), "value");
    assert_eq!(reader.next(), Some((3, 30)));
    assert_eq!(reader.next(), None);
    assert!(saved.eq([(1, 11), (3, 30)]));
    let (chain, payload) = one.into_parts();
    drop(chain);
    assert_eq!(payload, "value");
    let mut fresh = pool.chain();
    fresh.try_push(4, 40).expect("head");
    fresh.try_push(5, 50).expect("tail");
    assert_eq!(two.try_push(6, 60), Err(capacity::Full));
    assert!(fresh.cursor().eq([(4, 40), (5, 50)]));
    assert!(two.cursor().eq([(2, 20)]));
}

#[test]
fn resumes_archive() {
    type Saved = (
        fifo::raw::Marks<2>,
        (fifo::raw::Marks<0>, fifo::raw::Marks<1>),
    );
    let pool = fifo::raw::Pool::try_new(3, (0_u8, 0_u64)).expect("pool");
    let mut one = pool.chain();
    let mut two = pool.chain();
    one.try_push(1, 10).expect("head");
    two.try_push(2, 20).expect("other");
    one.try_push(3, 30).expect("tail");
    let owner = fifo::raw::Archive::<_, Saved>::new(one.bind(4));
    let two = fifo::raw::Archive::<_, Saved>::new(two.bind(4));
    let (pair, tail) = owner.section().split();
    let mut scan = owner.section().walk(2_u32);
    let mut cursor = scan.borrow();
    assert_eq!(cursor.shift().expect("first").1.get(), 10);
    cursor.left().save::<1>();
    let other = two.section().split().0;
    assert!(other.resume::<1>().eq([(2, 20)]));
    let mut peer = other.walk(());
    assert_eq!(peer.borrow().shift().expect("other").0, 2);
    peer.borrow().save::<1>();
    assert_eq!(other.resume::<1>().next(), None);
    assert!(pair.resume::<1>().eq([(3, 30)]));
    assert_eq!(cursor.shift().expect("last").0, 3);
    cursor.right().right().save::<0>();
    assert_eq!(tail.split().1.resume::<0>().next(), None);
    assert!(pair.resume::<0>().eq([(1, 10), (3, 30)]));
    assert_eq!(*owner.payload(), 4);
    let chain = owner.into_chain();
    assert_eq!(chain.cursor().count(), 2);

    let nodes = depot::raw::Arena::<([u64; 4], ()), (), false>::try_new(1).expect("seat");
    let (_, seat) = unsafe { nodes.reserve() }
        .insert(([0; 4], ()))
        .take_with(());
    let owner = fifo::raw::Archive::<_, Saved>::new(seat.place((chain, 2_u32)));
    let mut scan = owner.section().walk(owner.owner().get().1);
    let mut path = scan.borrow();
    assert_eq!(path.left().shift().expect("head").0, 1);
    path.left().save::<1>();
    *path.state() -= 1;
    assert_eq!(path.right().plain().shift().expect("tail").0, 3);
    path.right().right().save::<0>();
    assert_eq!(path.cursor().state, 1);
    let (pair, tail) = owner.section().split();
    assert!(pair.resume::<1>().eq([(3, 30)]));
    assert_eq!(tail.split().1.resume::<0>().next(), None);
    pair.at::<0>().borrow().save::<1>();
    assert_eq!(pair.resume::<1>().next(), Some((1, 10)));
    let ((_, count), ()) = owner.into_chain().into_parts();
    assert_eq!(count, 2);
}
