use o3::buffer::storage::text::Prefix;

#[test]
fn borrowed_prefix() {
    const STOPS: u128 = (1 << b'|') | (1 << b';');
    let input = b"a\xc3\xa9|ab\xe2\x82\xac;\xe0\xa1;";
    let mut cursor = Prefix::new(input);
    assert_eq!(cursor.try_until::<STOPS>(), Ok(("aé", Some(b'|'))));
    assert_eq!(cursor.as_str(), "aé|");
    assert_eq!(cursor.take_ascii::<3>(), None);
    assert_eq!(cursor.take_ascii::<2>(), Some(b"ab"));
    let (text, marker) = cursor.try_until::<STOPS>().expect("second prefix");
    assert_eq!((text, marker), ("aé|ab€", Some(b';')));
    assert_eq!(text.as_ptr(), input.as_ptr());
    assert_eq!(cursor.try_until::<STOPS>(), Err(10..12));
    assert_eq!(cursor.take_ascii::<1>(), None);
    assert_eq!(cursor.as_str(), "aé|ab€;");
    assert_eq!(cursor.input(), input);

    let mut tail = Prefix::new(b"x\xff");
    assert_eq!(tail.try_until::<STOPS>(), Err(1..2));
    let mut last = Prefix::new(b"z");
    assert_eq!(last.take_ascii::<2>(), None);
    assert_eq!(last.try_until::<STOPS>(), Ok(("z", None)));
}
