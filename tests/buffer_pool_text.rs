use o3::buffer::pool::{Draft, Pool, RepairError};

#[test]
fn retained_repair() {
    let pool = Pool::try_new(1, 64).expect("pool");
    let span = pool.try_copy_mut(&[0xff; 7]).expect("space").expect("slot");
    let mut span = Draft::<8>::try_new(span).err().expect("short prefix");
    assert_eq!(span.as_slice(), &[0xff; 7]);
    let wire = b"abc$\xc0\x03\xa9\xe2\x82X\xed\xa0\x80\xf4\x90\x80\x80";
    span.try_append(b"-xx").expect("lead").commit();
    span.try_append(wire).expect("value").commit();
    span.try_append(b"!").expect("end").commit();
    let address = span.as_slice().as_ptr();
    let mut draft = Draft::<8>::try_new(span).expect("header");
    assert!(matches!(
        draft.repair::<b'$'>(2..3, 3, u8::checked_add),
        Err(RepairError::Bounds { destination: 3, .. })
    ));
    let (range, before) = draft
        .repair::<b'$'>(2..2 + wire.len(), 1, u8::checked_add)
        .expect("repair");
    let text = "abcé??X???????";
    assert_eq!(range, 1..1 + text.len());
    before[0] = 0xfe;
    assert_eq!(draft.bytes().last(), Some(&b'!'));
    let (prefix, tail) = draft.parts();
    prefix.fill(0xff);
    tail[0] = 0x80;
    let marked = draft.freeze(1);
    assert_eq!(marked.owner().as_slice().as_ptr(), address);
    assert_eq!(marked.as_ref()[8], 0xfe);
    assert_eq!(marked.as_str(), Some(text));
    assert_eq!(marked.into_bytes().as_slice().last(), Some(&0x80));
    assert_eq!(pool.available(), 1);

    for empty in [false, true] {
        let span = pool.try_copy_mut(&[0xff; 8]).expect("space").expect("slot");
        let mut draft = Draft::<8>::try_new(span).expect("header");
        if empty {
            draft
                .repair::<b'$'>(0..0, 0, u8::checked_add)
                .expect("empty");
        }
        assert_eq!(draft.freeze(0).as_str(), empty.then_some(""));
    }
}
