use o3::{
    base::num::bounded,
    buffer::write::{self, Digits, Sink as _, consume},
};
use std::mem::MaybeUninit;

#[test]
fn decimal_width() {
    for exponent in 0..=20 {
        let pivot = 10_u64.saturating_pow(exponent);
        for value in [pivot - 1, pivot, pivot.saturating_add(1)] {
            let expected = value.to_string();
            let digits = Digits::tabled(value);
            assert_eq!(digits.width(), Digits::new(value).width());
            let mut bytes = [MaybeUninit::uninit(); 21];
            let mut out = write::raw::Slice::uninit(&mut bytes[1..=expected.len()]);
            assert_eq!(out.try_fill(&digits), Some(expected.len()));
            assert_eq!(out.as_ref(), expected.as_bytes());
        }
    }
    let mut bytes = [b'#'; 20];
    assert_eq!(Digits::write_len(100, &mut bytes), b"100");
    assert_eq!(&bytes[..17], &[b'#'; 17]);
    assert_eq!(Digits::write_u32(u32::MAX, &mut [0; 10]), b"4294967295");
    let pair = bounded::raw::NonZeroU32::<1, 99>::exact::<99>();
    assert_eq!(Digits::pair(pair, &Digits::PAIRS), b"99");
}

#[test]
fn groups_digits() {
    let mut bytes = [b'#'; 8];
    let mut out = write::raw::Slice::new(&mut bytes[1..7]);
    out.write_slice(b"p").expect("prefix");
    let short = Digits::short(bounded::raw::U32::exact::<9>());
    assert_eq!(
        short.try_group(&mut out, [b"a", b"b"], [b"c", b"de"]),
        consume::Error::check(6, 5)
    );
    assert_eq!(out.as_ref(), b"p");
    assert_eq!(&bytes, b"#p######");

    let mut backing = [MaybeUninit::uninit(); 27];
    let mut out = write::raw::Slice::uninit(&mut backing[1..]);
    short
        .try_group(&mut out.reborrow(), [b"a", b"b"], [b"c", b"de"])
        .expect("group");
    Digits::padded(42)
        .try_group(&mut out, [], [])
        .expect("padded");
    assert_eq!(out.as_ref(), b"ab9cde00000000000000000042");
}
