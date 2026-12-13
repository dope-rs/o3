use std::mem::MaybeUninit;

use o3::buffer::write::{self, Pair, Sink as _, Suffix};

#[test]
fn pairs_writes() {
    let mut small = [0xcc; 8];
    let mut out = write::raw::Slice::new(&mut small);
    out.write_byte(1).expect("prefix");
    let Err(error) = Pair::try_new(&mut out, b"ab", b"c", b"d", b"body") else {
        panic!("must reject the complete extent");
    };
    let (need, room) = error.into_parts();
    assert_eq!((need.get(), room), (8, 7));
    assert_eq!(out.len(), 1);
    assert_eq!(small, [1, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc]);

    let mut spare = [MaybeUninit::uninit(); 12];
    let align = spare[7..].as_ptr().align_offset(4);
    let mut out = write::raw::Slice::uninit(&mut spare[1..]);
    out.write_byte(2).expect("prefix");
    {
        let mut pair = Pair::try_new(&mut out, b"head", b"", b"!", b"abcde").expect("exact");
        let mut parts = pair.parts();
        assert_eq!(parts.align_offset::<4>(), align);
        {
            let mut lead = parts.prefix(3);
            assert!(lead.take::<4>().is_none());
            assert!(lead.take::<2>().is_some());
            let (bytes, grant) = lead.take::<2>().expect("retry");
            assert_eq!(bytes, b"ab");
            grant.write(*b"xy");
            assert_eq!(lead.len(), 1);
        }
        let mut right = parts.prefix(usize::MAX);
        let (rest, grant) = right.take::<3>().expect("original tail");
        grant.write(*rest);
        assert!(right.is_empty());
    }
    assert_eq!(out.as_ref(), &[2]);
    let mut pair = Pair::try_new(&mut out, b"ab", b"c", b"d", b"12345").expect("retry");
    pair.parts().take::<2>().expect("partial").1.write(*b"56");
    pair.commit();
    Pair::try_new(&mut out, b"2", b"", b"", b"end")
        .expect("exact tail")
        .copy();
    assert_eq!(out.into_mut(), b"\x02abcd562end");

    let mut bytes = Vec::with_capacity(8);
    bytes.push(3);
    let base = bytes.as_ptr();
    assert!(Suffix::try_reserve(&mut bytes, b"lost").is_ok());
    assert_eq!(bytes, [3]);
    let owner = Suffix::try_reserve(&mut bytes, b"")
        .expect("empty")
        .commit();
    let owner = Suffix::try_reserve(owner, b"xyz").expect("suffix").commit();
    let mut pair = Pair::from(Suffix::try_reserve(owner, b"abc!").expect("scratch"));
    let mut parts = pair.parts();
    let (src, grant) = parts.take::<3>().expect("group");
    let mut value = *src;
    value.make_ascii_uppercase();
    grant.write(value);
    pair.append();
    assert_eq!(bytes, b"\x03xyzABC");
    assert_eq!(bytes.as_ptr(), base);
}
