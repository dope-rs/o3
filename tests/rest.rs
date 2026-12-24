use o3::data::bytes;

pub mod common;

#[test]
fn takes() {
    let mut rest = bytes::Rest::from(&b"abcdef"[..]);
    for (count, left) in [
        (0, &b"abcdef"[..]),
        (2, b"cdef"),
        (3, b"f"),
        (1, b""),
        (7, b""),
    ] {
        rest.take(count);
        assert_eq!(rest.as_ref(), left);
    }
}

#[test]
fn puts() {
    use common::Dice;
    let mut dice = Dice::default();
    let mut rest = bytes::Rest::<Vec<u8>>::default();
    let mut want = Vec::new();
    for _ in 0..20_000 {
        let word = dice.word().to_le_bytes();
        let more = &word[..dice.below(9)];
        rest.put(more);
        want.extend(more);
        for byte in rest.as_mut().iter_mut().chain(&mut want) {
            *byte ^= 1;
        }
        let gone = dice.below(want.len() + 1);
        rest.take(gone);
        want.drain(..gone);
        assert_eq!(rest.as_ref(), want);
    }
}
