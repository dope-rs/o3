use o3::depot::{Bounds, queue::pool};

#[test]
fn rotates_lanes() {
    let plan = pool::Plan::new(3, 2).expect("two lanes");
    let mut lanes = pool::Duplex::<u8, u8, u64, u8>::try_new(plan).expect("lanes");
    let outside = Bounds {
        index: 2,
        capacity: 2,
    };
    assert_eq!(lanes.try_bind_mut(2).err(), Some(outside));
    {
        let (mut sent, mut ready, mut inbox) = lanes.try_bind_mut(1).expect("second");
        sent.vacant().expect("outbound").append(11);
        ready.vacant().expect("ready").append(12);
        *sent.into_state() = 5;
        inbox.try_push(1).expect("first");
    }
    let mut inbox = lanes.try_bind_mut(0).expect("first").2;
    inbox.try_push(2).expect("second");
    {
        let (mut sent, mut ready, mut inbox) = lanes.try_bind_mut(1).expect("second");
        assert_eq!(sent.pop_front(), Some(11));
        assert_eq!(ready.pop_front(), Some(12));
        inbox.try_push(3).expect("third");
        assert_eq!(inbox.try_push(4).err().expect("full").capacity(), 3);
    }
    assert_eq!(lanes.available(), 3);
    {
        let first = lanes.front().expect("head");
        assert_eq!(first.get(), (1, &1, &5));
        let second = first.skip().expect("skip suspended");
        assert_eq!(second.get(), (0, &2, &0));
        let front = second.retain();
        assert_eq!((front.index(), *front.get()), (0, 2));
    }
    let (item, state) = lanes.front().expect("retained").retain().remove();
    assert_eq!(item, 2);
    *state = 9;
    assert!(lanes.views().map(|lane| *lane.state()).eq([9, 5]));
    let mut inbox = lanes.try_bind_mut(0).expect("first").2;
    assert_eq!(inbox.capacity(), 3);
    inbox.try_push(4).expect("vacancy");
    lanes.try_bind_mut(1).expect("second").2.clear();
    assert!(lanes.has_incoming());
    let last = lanes.front().expect("only");
    assert_eq!(last.get(), (0, &4, &9));
    assert!(last.skip().is_none());
    assert_eq!(lanes.front().expect("rotated").get(), (0, &4, &9));
    lanes.discard();
    assert!(!lanes.has_incoming());
}
