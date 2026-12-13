use o3::buffer::storage::text::{Split, SplitError};

#[test]
fn split_prepend() {
    let mut tail = String::with_capacity(32);
    tail.push_str("payload 🦀");
    let address = tail.as_ptr();
    let mut split = Split::<2>::try_prepend("é", tail).expect("split");
    assert_eq!(split.as_slice().as_ptr(), address);
    *split.prefix_mut() = [0xff, 0x80];
    assert_eq!(&split.as_slice()[..2], &[0xff, 0x80]);
    assert_eq!(split.parts(), ("é", "payload 🦀"));

    let empty = Split::<1>::try_prepend("", String::new()).expect("grow");
    assert_eq!(empty.as_slice(), &[0]);
    assert_eq!(empty.parts(), ("", ""));
}

#[test]
fn split_recovery() {
    let bytes = b"\xffa\xc3\xa9b".to_vec();
    let address = bytes.as_ptr();
    let split = Split::<1>::try_new(bytes, 4).expect("split");
    assert_eq!(split.as_slice().as_ptr(), address);
    assert_eq!(split.parts(), ("aé", "b"));
    for cut in [0, 6] {
        assert!(matches!(
            Split::<1>::try_new(split.as_slice().to_vec(), cut),
            Err(SplitError::Range { start: 1, end, len: 5 }) if end == cut
        ));
    }
    assert!(matches!(
        Split::<1>::try_new(split.as_slice().to_vec(), 3),
        Err(SplitError::Head(e)) if e.valid_up_to() == 1 && e.error_len().is_none()
    ));
    assert!(matches!(
        Split::<1>::try_new(b"\xffab\x80".to_vec(), 2),
        Err(SplitError::Tail(e)) if e.valid_up_to() == 1 && e.error_len() == Some(1)
    ));
}
