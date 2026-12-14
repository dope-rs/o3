use o3::buffer::write::{Commit, Fill, raw::Spare};
use std::mem::MaybeUninit;

#[test]
fn commit_limit() {
    let mut buffer = [MaybeUninit::new(0u8); 1];
    for (mut count, written, end) in [(u32::MAX, 0, u32::MAX), (0, 1, 1)] {
        let mut spare = Spare::from_parts(&mut buffer, &mut count);
        assert_eq!(spare.write(&[1]), written);
        Commit::commit(spare);
        assert_eq!(count, end);
    }
}

#[test]
fn drain_limit() {
    let mut buffer = [MaybeUninit::new(0u8); 4];
    for (mut source, fill, end, rest) in [
        (&[1, 2, 3, 4][..], Fill::Full, u32::MAX, &[3, 4][..]),
        (&[1][..], Fill::Partial, u32::MAX - 1, &[]),
    ] {
        let mut count = u32::MAX - 2;
        let spare = Spare::from_parts(&mut buffer, &mut count);
        assert_eq!(spare.drain(&mut source), fill);
        assert_eq!((count, source), (end, rest));
    }
}

#[test]
fn tail_limit() {
    let mut buffer = [MaybeUninit::new(0u8); 4];
    let mut count = u32::MAX - 2;
    let spare = Spare::from_parts(&mut buffer, &mut count);
    let spare = spare.try_tail::<3>(0).err().expect("tail");
    let spare = spare.try_tail::<1>(2).err().expect("minimum");
    let Ok(tail) = spare.try_tail::<1>(1) else {
        unreachable!("capacity")
    };
    assert_eq!(tail.remaining(), 1);
}
