pub mod common;

use common::alloc::{AlignedZst, Rows};
use o3::alloc::array;

#[test]
fn retained_records() {
    use array::raw::{Full, Layout};

    const ROOM: usize = 2 * size_of::<(&str, &[u8])>() + 7;
    let layout = Layout::<Rows>::new(ROOM, 0).expect("layout");
    let owner = layout.try_allocate().expect("records").bind::<()>(Rows);
    let mut loan = owner.try_lend().expect("exclusive");
    let mut area = loan.region();
    assert!(matches!(
        area.reborrow().try_records::<AlignedZst>(1),
        Err(64)
    ));
    let mut records = area.reborrow().try_records(2).expect("aligned");
    let first = records.try_copy_str("雪").expect("utf8");
    let blob = records.try_copy(&[1]).expect("blob");
    records.try_push((first, blob)).expect("first");
    let other = records.try_copy(&[2, 3, 4]).expect("next");
    let empty = records.try_copy_str("").expect("empty");
    records.try_push((empty, other)).expect("exact");
    assert_eq!(records.try_copy(&[5]), Err(0));
    assert_eq!(records.try_push((first, other)), Err(Full::Items(2)));
    assert_eq!(records.finish(), [("雪", &[1][..]), ("", &[2, 3, 4][..])]);

    let mut bytes = area.reborrow().try_records(1).expect("bytes");
    let held = bytes.try_copy(&[7; ROOM - 2]).expect("suffix");
    assert_eq!(bytes.try_push(42_u32), Err(Full::Bytes(2)));
    assert_eq!(bytes.try_copy_str("abc"), Err(2));
    assert!(bytes.finish().is_empty());
    assert_eq!(held, &[7; ROOM - 2]);

    let mut zst = area.try_records(1).expect("zero size");
    zst.try_copy(&[0; ROOM]).expect("full");
    zst.try_push(()).expect("logical item");
    assert_eq!(zst.finish(), &[()]);
}

#[test]
fn exclusive_region() {
    use array::raw::{Access, Layout};

    let layout = Layout::<Rows>::new(0, 0).expect("empty");
    let owner = layout.try_allocate().expect("storage").bind::<()>(Rows);
    drop(owner.try_lend().expect("initial"));
    let mut loan = owner.try_lend().expect("returned");
    assert!(matches!(owner.try_lend(), Err(Access::Borrowed)));
    let mut records = loan.region().try_records::<u8>(1).expect("valid type");
    owner.close();
    assert_eq!(owner.access(), Access::Closing);
    assert!(records.try_copy(&[]).expect("empty").is_empty());
    assert_eq!(records.try_push(1), Err(array::raw::Full::Bytes(0)));
    drop(loan);
    assert!(matches!(owner.try_lend(), Err(Access::Closed)));
    let layout = Layout::<Rows>::new(1, 0).expect("one");
    let owner = layout.try_allocate().expect("storage").bind::<u8>(Rows);
    let loan = owner.try_lend().expect("active");
    loan.source().retire(3);
    drop(loan);
    owner.close();
    assert!(matches!(owner.try_lend(), Err(Access::Retired(3))));
}
