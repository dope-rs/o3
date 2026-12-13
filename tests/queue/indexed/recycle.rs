use o3::depot::{capacity, queue::indexed::fifo};

#[test]
fn recycles_in_order() {
    let mut slots = fifo::Recycle::<_, _, (), 2>::try_new(capacity::Count::new(2)).expect("slots");
    let first = slots.front().expect("first").key();
    let front = slots.front().expect("unchanged");
    assert_eq!(front.key(), first);
    let second = front.insert(10, false).expect("second");
    let active = slots.get_mut(first).expect("active");
    assert!(!active.phase());
    active.update(11, true);
    let (value, retired) = slots.remove(first).expect("retire");
    assert_eq!(value, 11);
    let next = retired.requeue().expect("recycled");
    let head = slots.front().expect("pending");
    assert_eq!(head.key(), second);
    assert_eq!(head.insert(20, false), Some(next));
    assert!(slots.front().expect("last").insert(30, false).is_none());
    assert!(slots.remove(first).is_none());
    assert_eq!(slots.get(next), Some(&30));
    assert!(slots.remove(next).expect("final").1.requeue().is_none());
    assert_eq!(slots.remove(second).expect("discard").0, 20);
    assert!(slots.first().is_none());
}
