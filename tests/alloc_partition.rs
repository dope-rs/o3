pub mod common;

use common::alloc::Rows;
use o3::alloc::array;

#[test]
fn slots() {
    use array::raw::Layout;

    assert!(Layout::<Rows>::new(usize::MAX, 0).is_none());
    assert!(Layout::<Rows>::new(1, usize::MAX - 63).is_none());
    let owner = Layout::<Rows>::new(65, 8)
        .expect("plan")
        .try_allocate()
        .expect("storage")
        .bind::<()>(Rows);
    let mut loan = owner.try_lend().expect("records");
    let mut records = loan.region().try_records::<u8>(0).expect("aligned");
    let bytes = records.try_copy(&[4; 65]).expect("exact");
    let tail = owner.tail_ptr();
    assert_eq!(tail.addr() - bytes.as_ptr().addr(), 192);
    assert!(tail.addr().is_multiple_of(64));
    unsafe { tail.cast::<u64>().write(77) };
    assert!(owner.is_empty());
    assert!(owner.try_slots::<true>().is_none());
    let mut slots = owner.try_slots::<false>().expect("exclusive");
    assert!(owner.try_slots::<false>().is_none());
    assert_eq!(slots.next_slot().expect("cancelled").index(), 0);
    assert!(slots.last().is_none());
    for value in [11, 22, 33] {
        slots.next_slot().expect("vacancy").insert(value);
    }
    assert!(slots.next_slot().is_none());
    drop(slots);
    let mut slots = owner.try_slots::<true>().expect("published");
    assert!(owner.try_slots::<false>().is_none());
    assert!(owner.try_slots::<true>().is_none());
    assert!(slots.get_mut(3).is_none());
    *slots.get_mut(1).expect("initialized") = 44;
    drop(slots);
    assert!(!owner.is_empty());
    let mut slots = owner.try_slots::<false>().expect("retire");
    assert_eq!(slots.last().expect("last").pop(), (33, 2));
    drop(slots);
    assert!(owner.try_slots::<true>().is_none());
    let mut slots = owner.try_slots::<false>().expect("partial");
    assert!(slots.get_mut(2).is_none());
    assert!(slots.drain().rev().eq([44, 11]));
    slots.next_slot().expect("reused").insert(1);
    slots.next_slot().expect("second").insert(2);
    assert!(slots.drain().eq([1, 2]));
    drop(slots);
    assert!(owner.is_empty());
    assert_eq!(bytes, &[4; 65]);
    assert_eq!(unsafe { tail.cast::<u64>().read() }, 77);
}
