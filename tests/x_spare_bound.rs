use o3::buffer::write::{Commit, Fill, raw::Spare};
use std::mem::MaybeUninit;

#[test]
fn commit_limit() {
    let mut buffer = [MaybeUninit::new(0u8); 1];
    let mut count = u32::MAX;
    let mut spare = Spare::from_parts(&mut buffer, &mut count);
    assert_eq!(spare.write(&[1]), 0);
    Commit::commit(spare);
    assert_eq!(count, u32::MAX);

    let mut count = 0;
    let mut spare = Spare::from_parts(&mut buffer, &mut count);
    assert_eq!(spare.write(&[1]), 1);
    Commit::commit(spare);
    assert_eq!(count, 1);
}

#[test]
fn drain_limit() {
    let mut buffer = [MaybeUninit::new(0u8); 4];
    let mut count = u32::MAX - 2;
    let mut source: &[u8] = &[1, 2, 3, 4];
    let spare = Spare::from_parts(&mut buffer, &mut count);
    assert_eq!(spare.drain(&mut source), Fill::Full);
    assert_eq!(count, u32::MAX);
    assert_eq!(source, &[3, 4][..]);

    let mut count = u32::MAX - 2;
    let mut source: &[u8] = &[1];
    let spare = Spare::from_parts(&mut buffer, &mut count);
    assert_eq!(spare.drain(&mut source), Fill::Partial);
    assert_eq!(count, u32::MAX - 1);
    assert!(source.is_empty());
}

#[test]
fn tail_limit() {
    let mut buffer = [MaybeUninit::new(0u8); 4];
    let mut count = u32::MAX - 2;
    let spare = Spare::from_parts(&mut buffer, &mut count);
    assert!(spare.try_tail::<3>(0).is_err());

    let spare = Spare::from_parts(&mut buffer, &mut count);
    assert!(spare.try_tail::<1>(2).is_err());

    let spare = Spare::from_parts(&mut buffer, &mut count);
    let Ok(tail) = spare.try_tail::<1>(1) else {
        unreachable!("capacity")
    };
    assert_eq!(tail.remaining(), 1);
}
